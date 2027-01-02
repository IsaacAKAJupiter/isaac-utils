//! Keeps the choices in a file. The pairings are in the one of `link`.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::quality::Quality;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// The ID of the receiver to play sound on, also after a restart. Empty means off.
    pub sound_on: String,
    /// Whether the user last picked screen and sound, or only sound.
    pub picture: bool,
    /// Leaves the sound out along with a picture.
    pub muted: bool,
    pub monitor: String,
    /// Stands for the screen that the user picked in the dialog of a Linux desktop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
    pub quality: Quality,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            sound_on: String::new(),
            picture: true,
            muted: false,
            monitor: String::new(),
            screen: None,
            quality: Quality { long_side: 1920, fps: 60 },
        }
    }
}

pub struct Store {
    path: PathBuf,
    now: Mutex<Settings>,
}

impl Store {
    pub fn open(path: &Path) -> io::Result<Store> {
        let now = match std::fs::read(path) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Settings::default(),
            Err(e) => return Err(e),
        };
        link::save_private(path, &now)?;
        Ok(Store { path: path.into(), now: Mutex::new(now) })
    }

    pub fn get<T>(&self, get: impl FnOnce(&Settings) -> T) -> T {
        get(&self.now.lock().unwrap())
    }

    /// Saves what `edit` does.
    pub fn change<T>(&self, edit: impl FnOnce(&mut Settings) -> T) -> T {
        let mut now = self.now.lock().unwrap();
        let result = edit(&mut now);
        if let Err(e) = link::save_private(&self.path, &*now) {
            eprintln!("cast: could not save: {e}");
        }
        result
    }
}
