//! Sends the screen, at a quality that the receiver and the network can keep up with.

use std::cell::{Cell, RefCell};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW};
use windows::core::{HSTRING, Result};

use crate::cast::{Cast, End, Watcher};
use crate::encoder::{Controls, Encoder};
use crate::live::Choices;
use crate::peer::Peer;
use crate::quality::{Quality, SmoothnessWatch};
use crate::screen::Screen;
use crate::signaling::Error;

/// A still screen is sent again now and then, so it sharpens.
const FIRST_REPEAT: Duration = Duration::from_millis(25);
const LATER_REPEAT: Duration = Duration::from_millis(250);

const MIN_BITRATE: u32 = 1_000_000;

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

/// Sends until the cast ends, starting over whenever the choices or the screen change.
pub fn send(cast: &Arc<Cast>, peer: &Arc<Peer>, watcher: &impl Watcher) {
    let begin = Instant::now();
    while cast.goes_on() {
        let now = cast.live.get();
        if now.paused {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        let wanted = now.quality.within(&cast.supported);
        let limit = watcher.limit(wanted);
        let quality = limit.unwrap_or(wanted);
        watcher.sending(quality, limit.is_some());
        match send_until_change(cast, peer, &now, quality, begin) {
            Ok(true) => {
                eprintln!("cast: the receiver can't keep up with {quality}");
                watcher.struggles(wanted, quality);
            }
            Ok(false) => {}
            Err(e @ Error::Rejected(_)) => cast.end(End::Failed(e)),
            // Such as for an admin prompt, or when the resolution changes.
            Err(Error::Broken(e)) => {
                eprintln!("cast: picture: {e}");
                std::thread::sleep(Duration::from_millis(300));
            }
        }
    }
}

/// Returns whether it ended because the receiver can't keep up.
fn send_until_change(
    cast: &Arc<Cast>,
    peer: &Arc<Peer>,
    choices: &Choices,
    quality: Quality,
    begin: Instant,
) -> std::result::Result<bool, Error> {
    let mut screen = Screen::new(&choices.monitor, quality.long_side)?;
    let (its, to) = (cast.clone(), peer.clone());
    let bitrate = quality.max_bitrate();
    let encoder = Encoder::new(&screen.device, screen.size, quality.fps, bitrate, move |h264, at| {
        its.made.fetch_add(1, Relaxed);
        to.send_picture(h264, begin + at, (at.as_micros() * 9 / 100) as u32);
    })?;
    eprintln!("cast: sending {}x{} at {} fps with {}", screen.size.0, screen.size.1, quality.fps, encoder.name);
    *cast.adapting.lock().unwrap() = Some(Adapting::new(encoder.controls(), bitrate));

    let struggling = Cell::new(false);
    let watch = RefCell::new((SmoothnessWatch::new(), Instant::now(), cast.made.load(Relaxed)));
    let go_on = || {
        let (watch, second, before) = &mut *watch.borrow_mut();
        if second.elapsed() >= Duration::from_secs(1) {
            let made = cast.made.load(Relaxed);
            let bad = watch.is_struggling(made.wrapping_sub(*before), cast.shown.load(Relaxed));
            struggling.set(bad && quality.step_down() != quality);
            (*second, *before) = (Instant::now(), made);
        }
        let now = cast.live.get();
        let same = !now.paused && now.monitor == choices.monitor && now.quality == choices.quality;
        cast.goes_on() && same && !struggling.get()
    };
    let result = capture(&mut screen, &encoder, quality.fps, begin, go_on);
    *cast.adapting.lock().unwrap() = None;
    result.map(|_| struggling.get())
}

/// Gives the encoder each new picture while `go_on` says so, at most `fps` times a second.
fn capture(
    screen: &mut Screen,
    encoder: &Encoder,
    fps: u32,
    begin: Instant,
    go_on: impl Fn() -> bool,
) -> std::result::Result<(), Error> {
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
fn wait_for_change(screen: &mut Screen, wait: Duration) -> Result<bool> {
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

/// Reacts to what the receiver reports about the network.
pub struct Adapting {
    controls: Controls,
    max: u32,
    now: Mutex<(u32, Option<Instant>)>,
}

impl Adapting {
    pub fn new(controls: Controls, bitrate: u32) -> Self {
        Adapting { controls, max: bitrate, now: Mutex::new((bitrate, None)) }
    }

    pub fn keyframe(&self) -> Result<()> {
        let last = &mut self.now.lock().unwrap().1;
        if last.is_some_and(|at| at.elapsed() < Duration::from_millis(200)) {
            return Ok(());
        }
        *last = Some(Instant::now());
        self.controls.force_keyframe()
    }

    pub fn adapt(&self, lost: f32) -> Result<()> {
        let bitrate = &mut self.now.lock().unwrap().0;
        let next = next_bitrate(*bitrate, self.max, lost);
        if next != *bitrate {
            self.controls.set_bitrate(next)?;
            *bitrate = next;
        }
        Ok(())
    }
}

/// Less when packets get lost, and slowly more when they don't.
fn next_bitrate(now: u32, limit: u32, lost: f32) -> u32 {
    if lost > 0.1 {
        ((now as f32 * (1.0 - lost / 2.0)) as u32).max(MIN_BITRATE)
    } else if lost < 0.02 {
        (now + now / 12).min(limit)
    } else {
        now
    }
}

#[test]
fn bitrate_follows_loss() {
    assert_eq!(next_bitrate(10_000_000, 12_000_000, 0.5), 7_500_000);
    assert_eq!(next_bitrate(11_900_000, 12_000_000, 0.0), 12_000_000);
    assert_eq!(next_bitrate(MIN_BITRATE, 12_000_000, 1.0), MIN_BITRATE);
}
