//! What only works this way on Linux. `windows` has the same for Windows.

mod encoder;
mod portal;
mod screens;
mod speakers;
mod stream;

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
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

/// There is no separate app on Linux, and this one only runs once anyway.
pub struct OnlyOne;

impl OnlyOne {
    pub fn new(_on_second: impl Fn() + Send + 'static) -> Option<OnlyOne> {
        Some(OnlyOne)
    }
}

/// Ordinary apps can't go before others here.
pub struct UrgentProcess;

impl UrgentProcess {
    pub fn new() -> Self {
        UrgentProcess
    }
}

pub fn pc_name() -> String {
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    Some(name.trim()).filter(|name| !name.is_empty()).unwrap_or("Linux PC").into()
}

/// Waits a moment until there's something to read, or the other side closed the connection.
pub fn has_news(stream: &TcpStream) -> Result<bool> {
    let mut wanted = libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    match unsafe { libc::poll(&mut wanted, 1, 100) } {
        ..0 => match io::Error::last_os_error() {
            e if e.kind() == io::ErrorKind::Interrupted => Ok(false),
            e => Err(e.into()),
        },
        count => Ok(count > 0),
    }
}

/// Makes a file that other users can't read.
pub fn create_private(path: &Path) -> io::Result<File> {
    let _ = std::fs::remove_file(path); // One that's already there would keep who may read it.
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

/// The file itself is private, like the ones of SSH.
pub fn lock(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.into())
}

pub fn unlock(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.into())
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
