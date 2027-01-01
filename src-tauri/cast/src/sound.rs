//! Hands over whatever the PC plays, as Opus.

use std::time::{Duration, Instant};

use crate::signaling::Result;
use crate::system::Speakers;

pub const RATE: usize = 48_000;
/// 20 ms.
pub const FRAME: usize = RATE / 50;
const BITRATE: i32 = 160_000;

/// Calls `on_sound` with every 20 ms while `go_on` says so.
pub fn capture(mut on_sound: impl FnMut(&[u8]), go_on: impl Fn() -> bool) -> std::result::Result<(), opus::Error> {
    let mut encoder = opus::Encoder::new(RATE as u32, opus::Channels::Stereo, opus::Application::Audio)?;
    encoder.set_bitrate(opus::Bitrate::Bits(BITRATE))?;
    let mut packet = [0; 1500];
    while go_on() {
        // Starts over when the speakers change or are unplugged.
        let result = listen(
            |frame| match encoder.encode_float(frame, &mut packet) {
                Ok(length) => on_sound(&packet[..length]),
                Err(e) => eprintln!("cast: sound: {e}"),
            },
            &go_on,
        );
        if let Err(e) = result {
            eprintln!("cast: sound: {e}");
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    Ok(())
}

/// The system may give nothing while nothing plays, so gaps are filled with silence.
fn listen(mut on_frame: impl FnMut(&[f32]), go_on: &impl Fn() -> bool) -> Result<()> {
    let mut speakers = Speakers::open()?;
    let mut waiting = Vec::new();
    let (mut begin, mut sent) = (Instant::now(), 0);
    while go_on() {
        std::thread::sleep(Duration::from_millis(5));
        speakers.read(&mut waiting)?;
        let due = (begin.elapsed().as_secs_f64() * RATE as f64) as usize;
        let late = due.saturating_sub(sent + waiting.len() / 2);
        if late > RATE {
            (begin, sent) = (Instant::now(), 0); // The PC was asleep.
        } else if late > RATE / 10 {
            waiting.resize(waiting.len() + late * 2, 0.0);
        }
        let whole = waiting.len() / (FRAME * 2);
        waiting.chunks_exact(FRAME * 2).for_each(&mut on_frame);
        waiting.drain(..whole * FRAME * 2);
        sent += whole * FRAME;
    }
    Ok(())
}
