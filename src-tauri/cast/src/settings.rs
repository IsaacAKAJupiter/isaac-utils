//! Keeps the pairings and choices in a file, which the separate app, Isaac's Simple Screencast, can use too.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::{Engine, prelude::BASE64_STANDARD};
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::Generate;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::*;
use windows::core::Result;

use crate::quality::Quality;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub id: String,
    pub receivers: BTreeMap<String, Receiver>,
    /// The ID of the receiver to play sound on, also after a restart. Empty means off.
    pub sound_on: String,
    /// Whether the user last picked screen and sound, or only sound.
    pub picture: bool,
    /// Leaves the sound out along with a picture.
    pub muted: bool,
    pub monitor: String,
    pub quality: Quality,
    /// Only matters to the separate app.
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Receiver {
    pub name: String,
    pub address: String,
    /// Only this Windows user can unlock it.
    key: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            id: String::new(),
            receivers: BTreeMap::new(),
            sound_on: String::new(),
            picture: true,
            muted: false,
            monitor: String::new(),
            quality: Quality { long_side: 1920, fps: 60 },
            rest: Map::new(),
        }
    }
}

impl Settings {
    pub fn key_for(&self, receiver: &str) -> Option<Vec<u8>> {
        let locked = BASE64_STANDARD.decode(self.receivers.get(receiver)?.key.as_ref()?).ok()?;
        // One that can't be unlocked just has to be paired again.
        unlock(&locked).inspect_err(|e| eprintln!("cast: could not unlock a pairing: {e}")).ok()
    }

    pub fn is_paired(&self, receiver: &str) -> bool {
        self.receivers.get(receiver).is_some_and(|r| r.key.as_ref().is_some_and(|k| !k.is_empty()))
    }

    pub fn pair(&mut self, receiver: &str, name: &str, key: &[u8]) -> Result<()> {
        let key = Some(BASE64_STANDARD.encode(lock(key)?));
        let known = self.receivers.entry(receiver.into()).or_default();
        (known.name, known.key) = (name.into(), key);
        Ok(())
    }
}

pub struct Store {
    path: PathBuf,
    now: Mutex<Settings>,
}

impl Store {
    pub fn open(path: &Path) -> io::Result<Store> {
        let mut now: Settings = match std::fs::read(path) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Settings::default(),
            Err(e) => return Err(e),
        };
        if now.id.is_empty() {
            now.id = new_id();
        }
        write(path, &now)?;
        Ok(Store { path: path.into(), now: Mutex::new(now) })
    }

    pub fn get<T>(&self, get: impl FnOnce(&Settings) -> T) -> T {
        get(&self.now.lock().unwrap())
    }

    /// Saves what `edit` does.
    pub fn change<T>(&self, edit: impl FnOnce(&mut Settings) -> T) -> T {
        let mut now = self.now.lock().unwrap();
        let result = edit(&mut now);
        if let Err(e) = write(&self.path, &now) {
            eprintln!("cast: could not save: {e}");
        }
        result
    }
}

fn write(path: &Path, settings: &Settings) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Replaced in one go, so a crash can't leave half a file.
    let new = path.with_extension("json.new");
    std::fs::write(&new, serde_json::to_string_pretty(settings)?)?;
    std::fs::rename(new, path)
}

/// Something for receivers to recognize this PC by.
fn new_id() -> String {
    hex::encode(&Sha256::digest(EphemeralSecret::generate().public_key().to_sec1_bytes())[..8])
}

fn lock(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&blob(data), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        Ok(take(out))
    }
}

fn unlock(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&blob(data), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        Ok(take(out))
    }
}

/// Windows only reads from it.
fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() }
}

unsafe fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let data = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(blob.pbData.cast())));
        data
    }
}

#[test]
fn keeps_what_the_separate_app_saved() {
    let folder = std::env::temp_dir().join(format!("cast-settings-{}", new_id()));
    let path = folder.join("settings.json");
    std::fs::create_dir(&folder).unwrap();
    let key = BASE64_STANDARD.encode(lock(b"a key").unwrap());
    let saved = format!(
        r#"{{"id":"ab12","receivers":{{"tv":{{"name":"TV","address":"10.0.0.2:27800","key":"{key}"}},
        "old":{{"name":"Old","address":"","key":null}}}},"soundOn":"","picture":false,"muted":true,
        "monitor":"\\\\.\\DISPLAY2","quality":{{"longSide":1280,"fps":30}},"inStartMenu":true}}"#
    );
    std::fs::write(&path, &saved).unwrap();

    let store = Store::open(&path).unwrap();
    let now: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(now, serde_json::from_str::<Value>(&saved).unwrap());
    store.get(|s| {
        assert_eq!(s.key_for("tv").unwrap(), b"a key");
        assert_eq!((s.key_for("old"), s.is_paired("old"), s.is_paired("new")), (None, false, false));
        assert_eq!(s.quality, Quality { long_side: 1280, fps: 30 });
    });

    store.change(|s| s.pair("old", "Renamed", b"another").unwrap());
    let again = Store::open(&path).unwrap();
    assert_eq!(again.get(|s| s.key_for("old")).unwrap(), b"another");

    std::fs::write(&path, "broken").unwrap();
    assert!(Store::open(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"broken");
    std::fs::remove_dir_all(folder).unwrap();
}
