//! Casts the PC's screen and sound to a phone or TV that runs the companion app.
#![cfg(any(windows, target_os = "linux"))]

mod cast;
mod caster;
mod live;
mod peer;
mod picture;
mod quality;
mod settings;
mod signaling;
mod sound;
#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(not(windows), path = "linux/mod.rs")]
mod system;

pub use caster::{Caster, Command, Event, State};
pub use quality::Quality;
#[cfg(windows)]
pub use system::{ScreenPicture, picture_at};
