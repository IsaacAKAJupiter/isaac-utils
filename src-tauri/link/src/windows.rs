//! What only works this way on Windows. `unix.rs` has the same for other systems.

use std::fs::File;
use std::io;
use std::net::TcpStream;
use std::os::windows::io::AsRawSocket;
use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Networking::WinSock::{POLLRDNORM, SOCKET, WSAPOLLFD, WSAPoll};
use windows::Win32::Security::Cryptography::*;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW};
use windows::core::{HSTRING, PWSTR};

pub fn computer_name() -> String {
    let mut name = [0; 256];
    let mut length = name.len() as u32;
    match unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, Some(PWSTR(name.as_mut_ptr())), &mut length) } {
        Ok(()) if length > 0 => String::from_utf16_lossy(&name[..length as usize]),
        _ => "Windows PC".into(),
    }
}

/// Waits until there's something to read, or the other side closed the connection. Returns false after `wait`.
pub fn has_news(stream: &TcpStream, wait: Duration) -> io::Result<bool> {
    let fd = SOCKET(stream.as_raw_socket() as usize);
    let mut wanted = WSAPOLLFD { fd, events: POLLRDNORM, ..Default::default() };
    match unsafe { WSAPoll(&mut wanted, 1, wait.as_millis() as i32) } {
        ..0 => Err(io::Error::last_os_error()),
        count => Ok(count > 0),
    }
}

/// How many bytes this user can still save there.
pub fn free_space(folder: &Path) -> io::Result<u64> {
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None)? };
    Ok(free)
}

/// Other users can't read what's in this user's folders.
pub fn create_private(path: &Path) -> io::Result<File> {
    File::create(path)
}

/// Makes it unreadable for anyone but this user.
pub fn lock(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&blob(data), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        Ok(take(out))
    }
}

pub fn unlock(data: &[u8]) -> io::Result<Vec<u8>> {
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
