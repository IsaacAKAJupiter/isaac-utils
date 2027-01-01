//! What the user can change during a cast.

use std::sync::Mutex;
use std::sync::mpsc::SyncSender;

use crate::quality::Quality;

#[derive(Clone, Debug, PartialEq)]
pub struct Choices {
    pub paused: bool,
    /// Only matters along with a picture.
    pub sound: bool,
    /// Such as \\.\DISPLAY1. Empty means the main one.
    pub monitor: String,
    pub quality: Quality,
}

pub struct Live {
    now: Mutex<Choices>,
    /// Has a message while there's something new to show.
    changed: SyncSender<()>,
}

impl Live {
    pub fn new(now: Choices, changed: SyncSender<()>) -> Self {
        Live { now: Mutex::new(now), changed }
    }

    pub fn get(&self) -> Choices {
        self.now.lock().unwrap().clone()
    }

    pub fn edit(&self, edit: impl FnOnce(&mut Choices)) {
        edit(&mut self.now.lock().unwrap());
        self.show();
    }

    /// Lets the user see that something else changed.
    pub fn show(&self) {
        let _ = self.changed.try_send(());
    }
}
