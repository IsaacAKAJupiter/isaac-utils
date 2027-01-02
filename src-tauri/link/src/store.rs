//! Keeps this device's ID and the devices it's paired with in a file.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::{Engine, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::pairing::random;
use crate::system::{create_private, lock, unlock};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// What other devices recognize this one by.
    pub id: String,
    /// Whether others can find this device and pair with it.
    pub visible: bool,
    /// Where received files go, if not to the usual folder.
    pub folder: Option<PathBuf>,
    pub devices: BTreeMap<String, Device>,
    /// From a newer version.
    #[serde(flatten)]
    rest: Map<String, Value>,
}

/// One that this device is paired with.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    pub name: String,
    /// The last one that worked, with its port.
    pub address: String,
    /// Takes files from it without asking.
    pub always_accept: bool,
    /// Only this user can unlock it on Windows, or read it elsewhere.
    key: String,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { id: hex::encode(random::<8>()), visible: true, folder: None, devices: BTreeMap::new(), rest: Map::new() }
    }
}

impl Saved {
    pub fn key_for(&self, device: &str) -> Option<Vec<u8>> {
        let locked = BASE64_STANDARD.decode(&self.devices.get(device)?.key).ok()?;
        // One that can't be unlocked just has to be paired again. Without anything in it, anyone could prove it.
        unlock(&locked).inspect_err(|e| eprintln!("link: could not unlock a pairing: {e}")).ok().filter(|k| k.len() == 32)
    }
}

pub struct Store {
    path: PathBuf,
    now: Mutex<Saved>,
}

impl Store {
    pub fn open(path: &Path) -> io::Result<Store> {
        let now: Saved = match std::fs::read(path) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Saved::default(),
            Err(e) => return Err(e),
        };
        write(path, &now)?;
        Ok(Store { path: path.into(), now: Mutex::new(now) })
    }

    pub fn get<T>(&self, get: impl FnOnce(&Saved) -> T) -> T {
        get(&self.now.lock().unwrap())
    }

    /// Saves what `edit` does.
    pub fn change(&self, edit: impl FnOnce(&mut Saved)) -> io::Result<()> {
        let mut now = self.now.lock().unwrap();
        let mut new = now.clone();
        edit(&mut new);
        write(&self.path, &new)?;
        *now = new;
        Ok(())
    }

    pub fn pair(&self, id: &str, name: &str, address: &str, key: &[u8]) -> io::Result<()> {
        let key = BASE64_STANDARD.encode(lock(key)?);
        self.change(|s| {
            let device = s.devices.entry(id.into()).or_default();
            (device.name, device.address, device.key) = (name.into(), address.into(), key);
        })
    }

    /// Remembers where a device was, if that's news.
    pub fn met(&self, id: &str, name: &str, address: &str) {
        // One that can't listen has no address. The old one may work again later.
        let address = match address {
            "" => self.get(|s| s.devices.get(id).map(|d| d.address.clone())).unwrap_or_default(),
            address => address.to_owned(),
        };
        let is_news = |d: &Device| d.name != name || d.address != address;
        if self.get(|s| s.devices.get(id).is_some_and(is_news)) {
            let saved = self.change(|s| {
                if let Some(device) = s.devices.get_mut(id) {
                    (device.name, device.address) = (name.into(), address);
                }
            });
            if let Err(e) = saved {
                eprintln!("link: could not save: {e}");
            }
        }
    }
}

fn write(path: &Path, saved: &Saved) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Replaced in one go, so a crash can't leave half a file.
    let new = path.with_extension("json.new");
    let mut file = create_private(&new)?;
    file.write_all(serde_json::to_string_pretty(saved)?.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(new, path)
}

#[test]
fn keeps_pairings() {
    let folder = std::env::temp_dir().join(format!("link-store-{}", hex::encode(random::<8>())));
    let path = folder.join("devices.json");
    let store = Store::open(&path).unwrap();
    store.pair("ab12", "Laptop", "10.0.0.2:27800", &[7; 32]).unwrap();
    store.met("ab12", "Laptop", "10.0.0.3:27800");
    store.met("ab12", "Laptop", "");
    store.met("unknown", "Stranger", "10.0.0.4:27800");

    let again = Store::open(&path).unwrap();
    assert_eq!(again.get(|s| s.id.clone()), store.get(|s| s.id.clone()));
    assert_eq!(again.get(|s| s.key_for("ab12")).unwrap(), [7; 32]);
    assert_eq!(again.get(|s| s.devices["ab12"].address.clone()), "10.0.0.3:27800");
    assert_eq!(again.get(|s| s.devices.len()), 1);
    assert!(again.get(|s| s.key_for("unknown")).is_none());

    // A broken file isn't replaced, as it may still be rescued.
    std::fs::write(&path, "broken").unwrap();
    assert!(Store::open(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"broken");
    std::fs::remove_dir_all(folder).unwrap();
}
