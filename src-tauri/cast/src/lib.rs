//! Casts the PC's screen and sound to a phone or TV that runs the companion app.
#![cfg(windows)]

mod cast;
mod caster;
mod discovery;
mod encoder;
mod live;
mod monitors;
mod only_one;
mod peer;
mod picture;
mod quality;
mod screen;
mod settings;
mod signaling;
mod sound;
mod stop;

pub use caster::{Caster, Command, Event, State};
pub use quality::Quality;
