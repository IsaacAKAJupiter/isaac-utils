//! Casts this PC's real screen and sound to a stand-in for the phone. Needs a monitor, a graphics card that encodes H.264,
//! and a network, even one without a cable. On Linux the desktop has to share the screen without asking.
#![cfg(any(windows, target_os = "linux"))]

mod receiver;

use std::path::PathBuf;
use std::sync::mpsc::{Receiver as Events, channel};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use cast::{Caster, Command, Event, State};
use receiver::{Heard, Receiver};
use serde_json::{Value, json};

/// Only one may cast at a time.
static ALONE: Mutex<()> = Mutex::new(());

struct Pc {
    caster: Option<Caster>,
    events: Events<Event>,
    folder: PathBuf,
    _alone: MutexGuard<'static, ()>,
}

impl Pc {
    fn new(name: &str) -> Pc {
        let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&folder);
        let mut pc = Pc { caster: None, events: channel().1, folder, _alone: alone };
        pc.start();
        pc
    }

    fn start(&mut self) {
        let (to, events) = channel();
        let to = Mutex::new(to);
        self.events = events;
        let on_event = move |event| drop(to.lock().unwrap().send(event));
        self.caster = Some(Caster::new(&self.folder.join("settings.json"), on_event).unwrap());
    }

    fn say(&self, command: Value) {
        self.caster.as_ref().unwrap().obey(serde_json::from_value::<Command>(command).unwrap());
    }

    fn cast_to(&self, r: &Receiver, picture: bool) {
        self.say(json!({ "do": "start", "id": "", "name": "Typed", "address": r.address, "picture": picture }));
    }

    /// Others may come in between, as it also looks for real receivers.
    fn wait(&self, what: &str, right: impl Fn(&State) -> bool) -> State {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            match self.events.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(Event::State { state }) if right(&state) => return state,
                Ok(_) => {}
                Err(_) => panic!("never got {what}"),
            }
        }
    }

    fn pair(&self, r: &Receiver) {
        self.wait("the question for a PIN", |s| s.pin.is_some());
        self.say(json!({ "do": "pin", "pin": r.pin }));
        self.wait("a cast", is("casting"));
    }

    fn saved(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.folder.join("settings.json")).unwrap()).unwrap()
    }
}

fn is(phase: &str) -> impl Fn(&State) -> bool {
    move |s| serde_json::to_value(s.phase).unwrap() == phase
}

#[test]
fn starts_without_a_receiver() {
    let mut pc = Pc::new("without");
    pc.say(json!({ "do": "state" }));
    let first = pc.wait("the state", |_| true);
    assert!(is("off")(&first) && first.picture && first.sound);
    assert!(first.monitors.is_empty() != first.desktop.is_none());
    pc.say(json!({ "do": "choose", "fps": 30, "sound": false }));
    pc.say(json!({ "do": "picture", "picture": false }));
    pc.wait("the choices", |s| s.quality.fps == 30 && !s.sound && !s.picture);
    #[cfg(windows)] // Where the separate app is.
    assert!(Caster::new(&pc.folder.join("other.json"), |_| {}).is_err(), "two at once");

    // Nothing listens there, so it keeps trying until told to stop.
    pc.say(json!({ "do": "start", "id": "", "name": "Nobody", "address": "127.0.0.1:1", "picture": true }));
    pc.wait("a try", |s| is("waiting")(s) && s.on == "Nobody" && s.casting_picture);
    pc.say(json!({ "do": "stop" }));
    pc.wait("the end", is("off"));

    pc.caster = None;
    pc.start();
    pc.say(json!({ "do": "state" }));
    pc.wait("what was saved", |s| s.quality.fps == 30 && !s.sound && !s.picture);
}

#[test]
fn pairs_casts_and_stops() {
    let (mut pc, r) = (Pc::new("pairs"), Receiver::start());
    pc.cast_to(&r, true);
    pc.wait("the question for a PIN", |s| s.pin.as_ref().is_some_and(|p| !p.wrong && p.receiver == "Test TV"));
    pc.say(json!({ "do": "pin", "pin": "000000" }));
    pc.wait("another question", |s| s.pin.as_ref().is_some_and(|p| p.wrong));
    pc.say(json!({ "do": "pin", "pin": r.pin }));
    pc.wait("a cast", is("casting"));
    r.wait("a picture", |h| matches!(h, Heard::Picture));
    r.wait("sound", |h| matches!(h, Heard::Sound));
    pc.wait("the quality", |s| s.sending == "1080p at 60 fps" && !s.reduced);

    pc.say(json!({ "do": "choose", "paused": true }));
    r.wait("the pause", |h| *h == Heard::Pause(true));
    std::thread::sleep(Duration::from_millis(500)); // What was on its way.
    r.forget();
    std::thread::sleep(Duration::from_millis(700));
    assert!(!r.heard_any(|h| matches!(h, Heard::Picture | Heard::Sound)), "it kept sending");
    r.pause(false);
    pc.wait("the end of the pause", |s| !s.paused);
    r.wait("a picture again", |h| matches!(h, Heard::Picture));

    pc.say(json!({ "do": "choose", "longSide": 1280, "sound": false }));
    pc.wait("the new quality", |s| s.sending == "720p at 60 fps" && !s.reduced);
    std::thread::sleep(Duration::from_millis(500));
    r.forget();
    r.wait("a smaller picture", |h| matches!(h, Heard::Picture));
    assert!(!r.heard_any(|h| matches!(h, Heard::Sound)), "it kept sending sound");

    pc.say(json!({ "do": "stop" }));
    r.wait("the goodbye", |h| *h == Heard::Bye);
    pc.wait("the end", |s| is("off")(s) && s.message.is_empty());

    // The receiver knows it now.
    pc.cast_to(&r, true);
    r.wait("a proof", |h| *h == Heard::LetIn { resuming: false });
    pc.wait("a cast without a PIN", |s| is("casting")(s) && s.on == "Test TV");
    pc.caster = None;
    r.wait("the goodbye when it quits", |h| *h == Heard::Bye);
}

#[test]
fn comes_back_after_losing_the_connection() {
    let (pc, r) = (Pc::new("loses"), Receiver::start());
    pc.cast_to(&r, true);
    pc.pair(&r);
    r.wait("a picture", |h| matches!(h, Heard::Picture));
    r.hang_up();
    pc.wait("that it waits", is("waiting"));
    r.forget();
    r.wait("a second connection", |h| *h == Heard::LetIn { resuming: true });
    pc.wait("a second cast", is("casting"));
    r.wait("a picture", |h| matches!(h, Heard::Picture));

    r.say_bye();
    pc.wait("the end", |s| is("off")(s) && s.message.is_empty());
}

#[test]
fn carries_on_with_sound_after_a_restart() {
    let (mut pc, r) = (Pc::new("sound"), Receiver::start());
    pc.cast_to(&r, false);
    pc.pair(&r);
    r.wait("sound", |h| matches!(h, Heard::Sound));
    pc.caster = None;
    assert_eq!(pc.saved()["soundOn"], "test-tv");
    r.forget();
    pc.start();
    r.wait("a second connection", |h| *h == Heard::LetIn { resuming: true });
    r.wait("sound", |h| matches!(h, Heard::Sound));
    assert!(!r.heard_any(|h| matches!(h, Heard::Picture)));
    pc.wait("a cast", is("casting"));

    // Once the receiver forgets this PC, only the user can pair again.
    r.forget_pairing();
    r.hang_up();
    pc.wait("why it ended", |s| is("off")(s) && s.message == "Test TV no longer knows this PC. Pick it again to pair.");
    assert_eq!(pc.saved()["soundOn"], "");
}
