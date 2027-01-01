//! How sharp and smooth the picture is. The same rules as the companion app's Quality.kt.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The most a cast may use: pixels along the long side, and frames per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quality {
    pub long_side: u32,
    pub fps: u32,
}

impl std::fmt::Display for Quality {
    /// With the usual short name, such as 1080p for 1920 pixels wide.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}p at {} fps", (self.long_side * 9 + 8) / 16, self.fps)
    }
}

impl Quality {
    /// The best that the receiver supports within this. Smooth movement beats sharpness. An empty list means that the
    /// receiver doesn't know.
    pub fn within(self, supported: &[Quality]) -> Quality {
        let options =
            supported.iter().map(|s| Quality { long_side: self.long_side.min(s.long_side), fps: self.fps.min(s.fps) });
        let best = options.max_by_key(|q| (q.fps, q.long_side)).unwrap_or(self);
        Quality { long_side: best.long_side.max(320), fps: best.fps.max(10) }
    }

    /// Gives up sharpness before smoothness. At the bottom it returns the same.
    pub fn step_down(self) -> Quality {
        match self {
            Quality { long_side: 1281.., fps } => Quality { long_side: 1280, fps },
            Quality { long_side: 855.., fps } => Quality { long_side: 854, fps },
            Quality { long_side, fps: 31.. } => Quality { long_side, fps: 30 },
            bottom => bottom,
        }
    }

    pub fn max_bitrate(self) -> u32 {
        let bitrate = match self.long_side {
            ..=854 => 4_000_000,
            ..=1280 => 7_000_000,
            _ => 12_000_000,
        };
        if self.fps <= 30 { bitrate * 2 / 3 } else { bitrate }
    }
}

/// Decides when the receiver has been showing clearly fewer frames than were made, for too long.
pub struct SmoothnessWatch {
    settling: u32,
    bad: u32,
}

impl SmoothnessWatch {
    pub fn new() -> Self {
        SmoothnessWatch { settling: 5, bad: 0 }
    }

    /// Call it once a second. Returns true when it's time to step down.
    pub fn is_struggling(&mut self, made: u32, shown: u32) -> bool {
        if self.settling > 0 {
            self.settling -= 1;
            return false;
        }
        // With little movement the counts are too small to compare. Nothing shown at all means the connection dropped
        // out, which lower quality doesn't fix.
        let bad = made >= 20 && shown > 0 && shown * 4 < made * 3;
        self.bad = if bad { self.bad + 1 } else { 0 };
        self.bad >= 5
    }
}

/// How long to remember, as it may also have been the network.
const REMEMBER: Duration = Duration::from_secs(24 * 60 * 60);

/// What receivers turned out to keep up with, so that the next cast doesn't have to find out again.
#[derive(Default)]
pub struct Limits(Mutex<HashMap<String, Limit>>);

struct Limit {
    wanted: Quality,
    works: Quality,
    since: Instant,
}

impl Limits {
    pub fn add(&self, receiver: &str, wanted: Quality, works: Quality) {
        self.0.lock().unwrap().insert(receiver.into(), Limit { wanted, works, since: Instant::now() });
    }

    /// What to use instead of `wanted`, if anything.
    pub fn get(&self, receiver: &str, wanted: Quality) -> Option<Quality> {
        let limits = self.0.lock().unwrap();
        let limit = limits.get(receiver)?;
        (limit.wanted == wanted && limit.since.elapsed() < REMEMBER).then_some(limit.works)
    }

    /// Tries again, as the user picked something else.
    pub fn forget(&self) {
        self.0.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn q(long_side: u32, fps: u32) -> Quality {
        Quality { long_side, fps }
    }

    #[test]
    fn fits_the_receiver() {
        assert_eq!(q(1920, 60).within(&[]), q(1920, 60));
        assert_eq!(q(1920, 60).within(&[q(1920, 30), q(1280, 60)]), q(1280, 60));
        assert_eq!(q(1280, 30).within(&[q(1920, 60), q(854, 60)]), q(1280, 30));
        assert_eq!(q(1280, 30).max_bitrate(), 4_666_666);
        assert_eq!(q(1920, 60).to_string(), "1080p at 60 fps");
        assert_eq!(q(854, 30).to_string(), "480p at 30 fps");
    }

    #[test]
    fn steps_down_to_the_bottom() {
        let steps = [q(1920, 60), q(1280, 60), q(854, 60), q(854, 30), q(854, 30)];
        for pair in steps.windows(2) {
            assert_eq!(pair[0].step_down(), pair[1]);
        }
    }

    /// The second at which it says so, if any.
    fn struggles(made: u32, shown: u32) -> Option<u32> {
        let mut watch = SmoothnessWatch::new();
        (1..=60).find(|_| watch.is_struggling(made, shown))
    }

    #[test]
    fn notices_a_receiver_that_cannot_keep_up() {
        assert_eq!(struggles(60, 42), Some(10));
        assert_eq!(struggles(60, 46), None);
        assert_eq!(struggles(10, 1), None); // Hardly any movement.
        assert_eq!(struggles(60, 0), None); // No connection.
        let mut watch = SmoothnessWatch::new();
        assert!((0..60).all(|i| !watch.is_struggling(60, if i % 5 == 0 { 60 } else { 30 }))); // Only now and then.
    }

    #[test]
    fn remembers_limits_until_told_otherwise() {
        let limits = Limits::default();
        limits.add("tv", q(1920, 60), q(1280, 60));
        assert_eq!(limits.get("tv", q(1920, 60)), Some(q(1280, 60)));
        assert_eq!(limits.get("tv", q(1920, 30)), None);
        assert_eq!(limits.get("phone", q(1920, 60)), None);
        limits.forget();
        assert_eq!(limits.get("tv", q(1920, 60)), None);
    }
}
