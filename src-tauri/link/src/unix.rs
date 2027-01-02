//! What only works this way outside Windows. `windows.rs` has the same for Windows.

use std::fs::{File, OpenOptions};
use std::io;
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub fn computer_name() -> String {
    let mut name = [0u8; 256];
    let worked = unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) } == 0;
    let end = name.iter().position(|&b| b == 0).unwrap_or(0);
    let name = String::from_utf8_lossy(&name[..end]);
    // Some add a domain, such as .local on a Mac.
    let name = name.split('.').next().unwrap_or_default().trim();
    if worked && !name.is_empty() { name.into() } else { "Computer".into() }
}

/// Waits a moment until there's something to read, or the other side closed the connection.
pub fn has_news(stream: &TcpStream) -> io::Result<bool> {
    let mut wanted = libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    match unsafe { libc::poll(&mut wanted, 1, 100) } {
        ..0 => match io::Error::last_os_error() {
            e if e.kind() == io::ErrorKind::Interrupted => Ok(false),
            e => Err(e),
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
pub fn lock(data: &[u8]) -> io::Result<Vec<u8>> {
    Ok(data.into())
}

pub fn unlock(data: &[u8]) -> io::Result<Vec<u8>> {
    Ok(data.into())
}
