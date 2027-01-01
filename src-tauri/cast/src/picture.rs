//! Sends the screen, at a quality that the receiver and the network can keep up with.

use std::cell::{Cell, RefCell};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::cast::{Cast, End, Watcher};
use crate::live::Choices;
use crate::peer::Peer;
use crate::quality::{Quality, SmoothnessWatch};
use crate::signaling::{Error, Result};
use crate::system::{Controls, Screens, stream};

const MIN_BITRATE: u32 = 1_000_000;

/// Sends until the cast ends, starting over whenever the choices or the screen change.
pub fn send(cast: &Arc<Cast>, peer: &Arc<Peer>, screens: &Screens, watcher: &impl Watcher) {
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
        match send_until_change(cast, peer, screens, &now, quality, begin) {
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
    screens: &Screens,
    choices: &Choices,
    quality: Quality,
    begin: Instant,
) -> Result<bool> {
    let (its, to) = (cast.clone(), peer.clone());
    let on_video = move |h264: &[u8], at: Duration| {
        its.made.fetch_add(1, Relaxed);
        to.send_picture(h264, begin + at, (at.as_micros() * 9 / 100) as u32);
    };
    let struggling = Cell::new(false);
    let new_watch = || (SmoothnessWatch::new(), Instant::now(), cast.made.load(Relaxed));
    let watch = RefCell::new(new_watch());
    let on_start = |controls| {
        *cast.adapting.lock().unwrap() = Some(Adapting::new(controls, quality.max_bitrate()));
        watch.replace(new_watch());
    };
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
    let result = stream(screens, &choices.monitor, quality, begin, on_video, on_start, || cast.goes_on(), go_on);
    *cast.adapting.lock().unwrap() = None;
    result.map(|_| struggling.get())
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
