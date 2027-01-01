//! What only works this way on Windows. `linux` has the same for Linux.

mod encoder;
mod monitors;
mod only_one;
mod screen;
mod speakers;
mod stream;

use std::fs::File;
use std::io;
use std::net::TcpStream;
use std::os::windows::io::AsRawSocket;
use std::path::Path;
use std::sync::Arc;

use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::Networking::WinSock::{POLLRDNORM, SOCKET, WSAPOLLFD, WSAPoll};
use windows::Win32::Security::Cryptography::*;
use windows::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW};
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, PWSTR};

pub use encoder::Controls;
pub use monitors::{identify, monitors, thumbnails};
pub use only_one::OnlyOne;
pub use speakers::Speakers;
pub use stream::stream;

use crate::caster::{DesktopState, EncoderState};
use crate::live::Live;
use crate::settings::Store;
use crate::signaling::{Error, Result};

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Error::Broken(e.to_string())
    }
}

/// Windows lets apps see any screen, so there is nothing to keep.
pub struct Screens;

impl Screens {
    pub fn new(_: &Arc<Store>, _: &Arc<Live>) -> Self {
        Screens
    }

    pub fn state(&self) -> Option<DesktopState> {
        None
    }

    pub fn pick_again(&self) {}

    pub fn close(&self) {}
}

/// A cast finds out by itself.
pub fn check_encoder() {}

pub fn encoder_state() -> EncoderState {
    EncoderState::Fine
}

/// While this lives, the app gets its turn on time even when the PC is busy.
pub struct UrgentProcess;

impl UrgentProcess {
    pub fn new() -> Self {
        let _ = unsafe { SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS) };
        UrgentProcess
    }
}

impl Drop for UrgentProcess {
    fn drop(&mut self) {
        let _ = unsafe { SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS) };
    }
}

/// While this lives, its thread gets its turn before others and sleeps exactly.
pub struct UrgentThread(HANDLE);

impl UrgentThread {
    pub fn new(task: &str) -> Self {
        unsafe {
            timeBeginPeriod(1);
            UrgentThread(AvSetMmThreadCharacteristicsW(&HSTRING::from(task), &mut 0).unwrap_or_default())
        }
    }
}

impl Drop for UrgentThread {
    fn drop(&mut self) {
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.0);
            timeEndPeriod(1);
        }
    }
}

pub fn pc_name() -> String {
    let mut name = [0; 256];
    let mut length = name.len() as u32;
    match unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, Some(PWSTR(name.as_mut_ptr())), &mut length) } {
        Ok(()) if length > 0 => String::from_utf16_lossy(&name[..length as usize]),
        _ => "Windows PC".into(),
    }
}

/// Waits a moment until there's something to read, or the other side closed the connection.
pub fn has_news(stream: &TcpStream) -> Result<bool> {
    let fd = SOCKET(stream.as_raw_socket() as usize);
    let mut wanted = WSAPOLLFD { fd, events: POLLRDNORM, ..Default::default() };
    match unsafe { WSAPoll(&mut wanted, 1, 100) } {
        ..0 => Err(io::Error::last_os_error().into()),
        count => Ok(count > 0),
    }
}

/// Other users can't read what's in this user's folders.
pub fn create_private(path: &Path) -> io::Result<File> {
    File::create(path)
}

pub fn lock(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&blob(data), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        Ok(take(out))
    }
}

pub fn unlock(data: &[u8]) -> Result<Vec<u8>> {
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
