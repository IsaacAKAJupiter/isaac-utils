//! Finds other devices that run Isaac Utils, pairs with them and exchanges things with them, encrypted.

mod connection;
mod discovery;
mod link;
mod pairing;
mod stop;
mod store;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod system;

pub use link::{Command, Event, Link, Options, State};
