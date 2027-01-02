//! Finds other devices that run Isaac Utils, pairs with them and exchanges things with them, encrypted.

mod connection;
mod discovery;
mod files;
mod link;
mod pairing;
mod stop;
mod store;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod system;
mod transfer;

pub use connection::{Connection, Error, Hello};
pub use discovery::{Found, discover};
pub use link::{Command, Content, Event, Item, Link, Options, State, Status};
pub use stop::Stop;
pub use store::{Device, Store, save_private};
pub use system::computer_name;

/// What a device can do, as it tells others. Takes text.
pub const TEXT: &str = "text";
/// Takes files.
pub const FILES: &str = "files";
/// Takes pictures that were just taken, and puts them on the clipboard.
pub const PICTURES: &str = "pictures";
/// Can be asked to take a picture, which its user then does or not.
pub const CAMERA: &str = "camera";
/// Shows a cast, or plays its sound.
pub const CAST: &str = "cast";

/// What a computer can do.
pub(crate) fn computer_can() -> Vec<String> {
    vec![TEXT.into(), FILES.into(), PICTURES.into()]
}
