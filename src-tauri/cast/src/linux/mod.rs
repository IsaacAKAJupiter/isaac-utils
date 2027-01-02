//! What only works this way on Linux. `windows` has the same for Windows.

mod encoder;
mod portal;
mod screens;
mod speakers;
mod stream;

use std::collections::BTreeMap;
use std::time::Duration;

pub use encoder::{Controls, encoder_state};
pub use screens::Screens;
pub use speakers::Speakers;
pub use stream::stream;

use crate::caster::Monitor;
use crate::signaling::{Error, Result};

/// Finds out what can make the video, which takes a moment.
pub fn check_encoder() {
    let _ = encoder::find_encoder();
}

/// Only the desktop knows the monitors, and it shows its own list of them.
pub fn monitors() -> Vec<Monitor> {
    Vec::new()
}

pub fn thumbnails() -> BTreeMap<String, String> {
    BTreeMap::new()
}

pub fn identify(_: Duration) {}

/// Ordinary apps can't go before others here.
pub struct UrgentProcess;

impl UrgentProcess {
    pub fn new() -> Self {
        UrgentProcess
    }
}

impl From<gstreamer::glib::Error> for Error {
    fn from(e: gstreamer::glib::Error) -> Self {
        Error::Broken(e.to_string())
    }
}

impl From<gstreamer::glib::BoolError> for Error {
    fn from(e: gstreamer::glib::BoolError) -> Self {
        Error::Broken(e.to_string())
    }
}

impl From<gstreamer::StateChangeError> for Error {
    fn from(e: gstreamer::StateChangeError) -> Self {
        Error::Broken(e.to_string())
    }
}
