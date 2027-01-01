//! Captures and encodes the screen for as long as it's wanted.

use std::time::{Duration, Instant};

use crate::quality::Quality;
use crate::signaling::{Error, Result};

use super::encoder::{Controls, Encoder};
use super::screen::Screen;
use super::{Screens, UrgentThread};

/// A still screen is sent again now and then, so it sharpens.
const FIRST_REPEAT: Duration = Duration::from_millis(25);
const LATER_REPEAT: Duration = Duration::from_millis(250);

/// Hands over the encoded screen, and when each picture was made since `begin`, while `go_on` says so.
#[allow(clippy::too_many_arguments)] // The same as on Linux.
pub fn stream(
    _: &Screens,
    monitor: &str,
    quality: Quality,
    begin: Instant,
    on_video: impl FnMut(&[u8], Duration) + Send + 'static,
    on_start: impl FnOnce(Controls),
    _casting: impl Fn() -> bool,
    go_on: impl Fn() -> bool,
) -> Result<()> {
    let mut screen = Screen::new(monitor, quality.long_side)?;
    let encoder = Encoder::new(&screen.device, screen.size, quality.fps, quality.max_bitrate(), on_video)?;
    eprintln!("cast: sending {}x{} at {} fps with {}", screen.size.0, screen.size.1, quality.fps, encoder.name);
    on_start(encoder.controls());
    capture(&mut screen, &encoder, quality.fps, begin, go_on)
}

/// Gives the encoder each new picture while `go_on` says so, at most `fps` times a second.
fn capture(screen: &mut Screen, encoder: &Encoder, fps: u32, begin: Instant, go_on: impl Fn() -> bool) -> Result<()> {
    let _urgent = UrgentThread::new("Capture");
    let step = Duration::from_secs(1) / fps;
    let now = Instant::now();
    let (mut due, mut last, mut repeat, mut pending) = (now, now - LATER_REPEAT, FIRST_REPEAT, false);
    while go_on() {
        if !pending {
            let wait = (last + repeat).saturating_duration_since(Instant::now());
            let changed = wait_for_change(screen, wait.clamp(Duration::from_millis(1), Duration::from_millis(100)))?;
            if !changed && last.elapsed() < repeat {
                continue;
            }
            pending = changed;
        }
        // Screens aren't exactly on time, so a little early is fine.
        let early = (due - step / 4).saturating_duration_since(Instant::now());
        if !early.is_zero() {
            std::thread::sleep(early);
            pending |= screen.update(Duration::ZERO)?; // Takes the newest.
        }
        let since = Instant::now();
        while !encoder.is_ready() {
            if since.elapsed() > Duration::from_secs(1) {
                return Err(Error::Broken("the encoder is stuck".into()));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        encoder.encode(screen.picture()?, begin.elapsed())?;
        last = Instant::now();
        due += step;
        if last.saturating_duration_since(due) > step {
            due = last;
        }
        repeat = if pending { FIRST_REPEAT } else { LATER_REPEAT };
        pending = false;
    }
    Ok(())
}

/// Looks every millisecond instead of letting Windows wait. While Windows waits, it keeps the graphics card from the
/// encoder, whose last picture then only comes out after the wait.
fn wait_for_change(screen: &mut Screen, wait: Duration) -> windows::core::Result<bool> {
    let since = Instant::now();
    loop {
        if screen.update(Duration::ZERO)? {
            return Ok(true);
        }
        if since.elapsed() >= wait {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}
