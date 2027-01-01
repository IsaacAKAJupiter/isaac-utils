//! Finds receivers, and casts to the one the user picked until they stop it.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::cast::{End, Watcher, cast};
use crate::discovery::{Found, discover};
use crate::live::{Choices, Live};
use crate::quality::{Limits, Quality};
use crate::settings::Store;
use crate::signaling::{Error, Signaling};
use crate::stop::Stop;
use crate::system::{self, OnlyOne, Screens, pc_name};

const SEARCH_EVERY: Duration = Duration::from_secs(5);
const FORGET_AFTER: Duration = Duration::from_secs(20);

/// How long to try to get a picture back. Longer could put the screen on a TV when nobody expects it any more. Only sound
/// is tried for as long as it's on.
const PICTURE_RETRY: Duration = Duration::from_secs(60);

/// The receiver gives up then too.
const PIN_TIMEOUT: Duration = Duration::from_secs(120);

/// What the user does.
#[derive(Debug, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum Command {
    /// Asks for the state.
    State,
    /// Casts to a receiver, instead of any other. Without an ID, it's whatever has that address.
    Start {
        id: String,
        name: String,
        address: String,
        picture: bool,
    },
    Stop,
    Pin {
        pin: String,
    },
    /// Changes how to cast, now and next time.
    #[serde(rename_all = "camelCase")]
    Choose {
        paused: Option<bool>,
        sound: Option<bool>,
        monitor: Option<String>,
        long_side: Option<u32>,
        fps: Option<u32>,
    },
    /// Whether to cast the screen too next time.
    Picture {
        picture: bool,
    },
    Thumbnails,
    Identify,
    /// Lets the desktop ask for another screen, now or when the next cast starts.
    PickScreen,
}

/// What the user gets to see.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum Event {
    State {
        state: State,
    },
    /// Data URLs by the monitor's name.
    Thumbnails {
        images: BTreeMap<String, String>,
    },
    /// The user started the separate app, which leaves it to this one.
    Open,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub phase: Phase,
    /// What it casts to, or is trying to.
    pub on: String,
    /// Whether the screen is part of the cast.
    pub casting_picture: bool,
    /// Such as 1080p at 60 fps.
    pub sending: String,
    /// That's lower because the receiver couldn't keep up.
    pub reduced: bool,
    /// Why the last cast ended.
    pub message: String,
    pub pin: Option<PinState>,
    /// What the user last picked to cast.
    pub picture: bool,
    pub paused: bool,
    pub sound: bool,
    pub monitor: String,
    pub quality: Quality,
    pub receivers: Vec<ReceiverState>,
    pub monitors: Vec<Monitor>,
    /// Only if the desktop lets the user pick the screen. There are no monitors then.
    pub desktop: Option<DesktopState>,
    pub encoder: EncoderState,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Monitor {
    /// Such as \\.\DISPLAY1.
    pub name: String,
    pub number: u32,
    pub main: bool,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct DesktopState {
    /// Its dialog is open.
    pub picking: bool,
    /// It uses the same screen next time, without asking.
    pub remembers: bool,
}

/// What can make the video.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EncoderState {
    Checking,
    /// Nothing to tell the user.
    Fine,
    /// Although there is a graphics card.
    Processor,
    Missing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    #[default]
    Off,
    Connecting,
    Waiting,
    Casting,
}

/// The user has to type a PIN.
#[derive(Clone, Debug, Serialize)]
pub struct PinState {
    pub receiver: String,
    /// The last one was.
    pub wrong: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReceiverState {
    pub id: String,
    pub name: String,
    pub address: String,
    /// Found on the network just now.
    pub here: bool,
    pub paired: bool,
}

#[derive(Clone, Default)]
struct View {
    phase: Phase,
    on: Found,
    picture: bool,
    sending: Option<(Quality, bool)>,
    pin: Option<PinState>,
    message: String,
}

/// Why it can't connect.
enum Refusal {
    /// Only the user can start that.
    NeedsPairing,
    Error(Error),
}

impl From<Error> for Refusal {
    fn from(e: Error) -> Self {
        Refusal::Error(e)
    }
}

enum Job {
    Start { to: Found, picture: bool, asked: bool },
    Stop,
    Quit,
}

struct Shared {
    store: Arc<Store>,
    screens: Screens,
    live: Arc<Live>,
    limits: Limits,
    view: Mutex<View>,
    seen: Mutex<HashMap<String, (Found, Instant)>>,
    typed: Mutex<Option<Sender<String>>>,
    quit: Stop,
    making_thumbnails: AtomicBool,
    on_event: Box<dyn Fn(Event) + Send + Sync>,
}

/// Casts until it's dropped, which first tells the receiver.
pub struct Caster {
    shared: Arc<Shared>,
    jobs: Sender<Job>,
    threads: Vec<JoinHandle<()>>,
    _only_one: OnlyOne,
}

impl Caster {
    /// Carries on with sound that was on last time. The error is meant for the user.
    pub fn new(settings: &Path, on_event: impl Fn(Event) + Send + Sync + 'static) -> Result<Caster, String> {
        let on_event = Arc::new(on_event);
        let to = on_event.clone();
        let only_one = OnlyOne::new(move || to(Event::Open)).ok_or(
            "Isaac's Simple Screencast is already running on its own. Right-click its icon near the clock and quit it, \
             then try again.",
        )?;
        let store = Arc::new(Store::open(settings).map_err(|e| format!("The cast settings could not be opened: {e}"))?);
        let choices =
            store.get(|s| Choices { paused: false, sound: !s.muted, monitor: s.monitor.clone(), quality: s.quality });
        let (changed, changes) = sync_channel(1);
        let (jobs, todo) = channel();
        let live = Arc::new(Live::new(choices, changed));
        let shared = Arc::new(Shared {
            screens: Screens::new(&store, &live),
            store,
            live,
            limits: Limits::default(),
            view: Mutex::default(),
            seen: Mutex::default(),
            typed: Mutex::default(),
            quit: Stop::default(),
            making_thumbnails: AtomicBool::new(false),
            on_event: Box::new(move |event| on_event(event)),
        });
        let sound_on = shared.store.get(|s| {
            let r = s.receivers.get(&s.sound_on)?;
            Some(Found { id: s.sound_on.clone(), name: r.name.clone(), address: r.address.clone() })
        });
        if let Some(to) = sound_on {
            let _ = jobs.send(Job::Start { to, picture: false, asked: false });
        }
        let run = |work: fn(&Arc<Shared>)| {
            let shared = shared.clone();
            std::thread::spawn(move || work(&shared))
        };
        let mut threads = vec![run(Shared::search)];
        run(|shared| {
            system::check_encoder();
            shared.live.show();
        });
        let its = shared.clone();
        threads.push(std::thread::spawn(move || its.work(todo)));
        let its = shared.clone();
        threads.push(std::thread::spawn(move || {
            while !its.quit.is_stopped() {
                if changes.recv_timeout(Duration::from_millis(500)).is_ok() {
                    its.send_state();
                }
            }
        }));
        Ok(Caster { shared, jobs, threads, _only_one: only_one })
    }

    pub fn obey(&self, command: Command) {
        let shared = &self.shared;
        match command {
            Command::State => shared.send_state(),
            Command::Start { id, name, address, picture } => {
                let _ = self.jobs.send(Job::Start { to: Found { id, name, address }, picture, asked: true });
            }
            Command::Stop => drop(self.jobs.send(Job::Stop)),
            Command::Pin { pin } => {
                if let Some(to) = shared.typed.lock().unwrap().take() {
                    let _ = to.send(pin);
                }
            }
            Command::Choose { paused, sound, monitor, long_side, fps } => {
                if long_side.is_some() || fps.is_some() {
                    shared.limits.forget();
                }
                shared.live.edit(|c| {
                    c.paused = paused.unwrap_or(c.paused);
                    c.sound = sound.unwrap_or(c.sound);
                    c.quality.long_side = long_side.unwrap_or(c.quality.long_side);
                    c.quality.fps = fps.unwrap_or(c.quality.fps);
                    if let Some(monitor) = monitor {
                        c.monitor = monitor;
                    }
                });
                let now = shared.live.get();
                shared.store.change(|s| (s.muted, s.monitor, s.quality) = (!now.sound, now.monitor, now.quality));
            }
            Command::Picture { picture } => {
                shared.store.change(|s| s.picture = picture);
                shared.send_state();
            }
            Command::Thumbnails => {
                if !shared.making_thumbnails.swap(true, SeqCst) {
                    let shared = shared.clone();
                    std::thread::spawn(move || {
                        let images = system::thumbnails();
                        shared.making_thumbnails.store(false, SeqCst);
                        (shared.on_event)(Event::Thumbnails { images });
                    });
                }
            }
            Command::Identify => {
                std::thread::spawn(|| system::identify(Duration::from_secs(2)));
            }
            Command::PickScreen => shared.screens.pick_again(),
        }
    }
}

impl Drop for Caster {
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::Quit);
        self.shared.quit.stop();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Shared {
    /// Starts and stops casts, one after another.
    fn work(self: &Arc<Self>, todo: Receiver<Job>) {
        let mut running: Option<(Stop, JoinHandle<()>)> = None;
        for job in todo {
            // Waits until the receiver has heard about it.
            if let Some((stop, thread)) = running.take() {
                stop.stop();
                let _ = thread.join();
            }
            match job {
                Job::Start { to, picture, asked } => {
                    self.live.edit(|c| c.paused = false);
                    self.store.change(|s| s.sound_on = if picture { String::new() } else { to.id.clone() });
                    self.edit(|v| *v = View { phase: Phase::Connecting, on: to, picture, ..Default::default() });
                    let (shared, stop) = (self.clone(), Stop::default());
                    let its = stop.clone();
                    let thread = std::thread::spawn(move || {
                        let message = shared.keep_casting(&its, picture, asked);
                        shared.screens.close();
                        if !its.is_stopped() {
                            shared.store.change(|s| s.sound_on.clear());
                            shared.edit(|v| *v = View { message, ..Default::default() });
                        }
                    });
                    running = Some((stop, thread));
                }
                Job::Stop => {
                    self.store.change(|s| s.sound_on.clear());
                    self.edit(|v| *v = View::default());
                }
                Job::Quit => return, // Remembers what to carry on with next time.
            }
        }
    }

    fn edit(&self, edit: impl FnOnce(&mut View)) {
        edit(&mut self.view.lock().unwrap());
        self.live.show();
    }

    /// Connects again whenever the connection breaks. Returns why it gave up, for the user. If they `asked` for it, it may
    /// pair and take over from another sender. Otherwise it only carries on where it left off.
    fn keep_casting(&self, stop: &Stop, picture: bool, mut asked: bool) -> String {
        let mut lost_at = Instant::now();
        loop {
            let mut worked = false;
            let result = self.cast_once(stop, picture, asked, &mut worked);
            let name = self.view.lock().unwrap().on.name.clone();
            match result {
                _ if stop.is_stopped() => return String::new(),
                Ok(End::Here | End::There) => return String::new(),
                Ok(End::Failed(Error::Rejected(text))) | Err(Refusal::Error(Error::Rejected(text))) => return text,
                Err(Refusal::NeedsPairing) => return format!("{name} no longer knows this PC. Pick it again to pair."),
                Ok(End::Failed(e)) | Err(Refusal::Error(e)) => eprintln!("cast: not casting: {e}"),
            }
            if worked {
                (asked, lost_at) = (false, Instant::now());
            }
            if picture && lost_at.elapsed() > PICTURE_RETRY {
                return format!("Could not connect to {name}.");
            }
            self.edit(|v| v.phase = Phase::Waiting);
            // Comes back quickly after a hiccup, but doesn't pester a phone that has the app closed.
            stop.wait(Duration::from_secs(if lost_at.elapsed() < Duration::from_secs(60) { 1 } else { 5 }));
        }
    }

    /// Tries each address the receiver may have. Sets `worked` if anything got through.
    fn cast_once(&self, stop: &Stop, picture: bool, asked: bool, worked: &mut bool) -> Result<End, Refusal> {
        let mut last = Refusal::Error(Error::Broken("it has no address".into()));
        for address in self.addresses() {
            match self.connect(stop, &address, picture, asked) {
                Ok(signaling) => {
                    stop.closes(None); // From here on, stopping first tells the receiver.
                    let watcher =
                        Watching { shared: self, receiver: signaling.peer.id.clone(), worked: AtomicBool::new(false) };
                    let end = cast(stop, signaling, picture.then_some(&self.screens), &self.live, &watcher);
                    *worked = watcher.worked.into_inner();
                    return Ok(end);
                }
                Err(Refusal::Error(e @ Error::Broken(_))) if !stop.is_stopped() => {
                    eprintln!("cast: {address}: {e}");
                    last = e.into();
                }
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }

    fn addresses(&self) -> Vec<String> {
        let on = self.view.lock().unwrap().on.clone();
        let seen = self.seen.lock().unwrap().get(&on.id).map(|(f, _)| f.address.clone());
        let mut all: Vec<_> = seen.into_iter().chain([on.address]).filter(|a| !a.is_empty()).collect();
        all.dedup();
        all
    }

    fn connect(&self, stop: &Stop, address: &str, picture: bool, asked: bool) -> Result<Signaling, Refusal> {
        let own_id = self.store.get(|s| s.id.clone());
        let mut s = Signaling::connect(address, &pc_name(), &own_id, !asked, stop)?;
        let (id, name) = (s.peer.id.clone(), s.peer.name.clone());
        let wanted = self.view.lock().unwrap().on.id.clone();
        if !wanted.is_empty() && wanted != id {
            return Err(Error::Broken("another device has that address now".into()).into());
        }
        let key = self.store.get(|s| s.key_for(&id)).filter(|_| s.is_known);
        match key {
            Some(key) => s.prove(&key)?,
            None if !asked => return Err(Refusal::NeedsPairing),
            None => {
                let key = self.pair(stop, &mut s)?;
                self.store.change(|s| s.pair(&id, &name, &key)).map_err(Error::from)?;
            }
        }
        self.store.change(|s| {
            let r = s.receivers.entry(id.clone()).or_default();
            (r.name, r.address) = (name.clone(), address.into());
            if !picture {
                s.sound_on = id.clone();
            }
        });
        self.edit(|v| v.on = Found { id, name, address: address.into() });
        Ok(s)
    }

    fn pair(&self, stop: &Stop, s: &mut Signaling) -> Result<[u8; 32], Error> {
        s.request_pairing()?;
        let mut wrong = false;
        loop {
            let pin = self.ask_pin(stop, &s.peer.name, wrong)?;
            if let Some(key) = s.try_pin(&pin)? {
                return Ok(key);
            }
            wrong = true;
        }
    }

    fn ask_pin(&self, stop: &Stop, receiver: &str, wrong: bool) -> Result<String, Error> {
        let (to, typed) = channel();
        *self.typed.lock().unwrap() = Some(to);
        self.edit(|v| v.pin = Some(PinState { receiver: receiver.into(), wrong }));
        let since = Instant::now();
        let result = loop {
            if let Ok(pin) = typed.recv_timeout(Duration::from_millis(50)) {
                break Ok(pin);
            }
            if stop.is_stopped() {
                break Err(Error::Broken("stopped".into()));
            }
            if since.elapsed() > PIN_TIMEOUT {
                break Err(Error::Rejected(format!("Nobody typed the PIN. Pick {receiver} again to get a new one.")));
            }
        };
        *self.typed.lock().unwrap() = None;
        self.edit(|v| v.pin = None);
        result
    }

    /// Keeps the list of receivers fresh. It rests during a cast, so that the phone's Wi-Fi can too.
    fn search(self: &Arc<Self>) {
        while !self.quit.is_stopped() {
            if self.view.lock().unwrap().phase != Phase::Casting {
                let found = discover(Duration::from_secs(2), |f| {
                    let old = self.seen.lock().unwrap().insert(f.id.clone(), (f.clone(), Instant::now()));
                    if old.is_none_or(|(old, _)| old != f) {
                        self.live.show();
                    }
                });
                if let Err(e) = found {
                    eprintln!("cast: could not search: {e}");
                }
                let mut seen = self.seen.lock().unwrap();
                let before = seen.len();
                seen.retain(|_, (_, at)| at.elapsed() < FORGET_AFTER);
                if seen.len() != before {
                    self.live.show();
                }
            }
            self.quit.wait(SEARCH_EVERY);
        }
    }

    /// The ones on the network, and then the ones paired before.
    fn receivers(&self) -> Vec<ReceiverState> {
        let mut all: BTreeMap<_, _> = self.store.get(|s| {
            let state = |(id, r): (&String, &crate::settings::Receiver)| {
                let paired = s.is_paired(id);
                let (name, address) = (r.name.clone(), r.address.clone());
                (id.clone(), ReceiverState { id: id.clone(), name, address, here: false, paired })
            };
            s.receivers.iter().map(state).collect()
        });
        for (id, (f, _)) in &*self.seen.lock().unwrap() {
            let paired = all.get(id).is_some_and(|r| r.paired);
            let Found { id, name, address } = f.clone();
            all.insert(id.clone(), ReceiverState { id, name, address, here: true, paired });
        }
        let mut all: Vec<_> = all.into_values().collect();
        all.sort_by(|a, b| (!a.here, &a.name, &a.id).cmp(&(!b.here, &b.name, &b.id)));
        all
    }

    fn send_state(&self) {
        let (view, now) = (self.view.lock().unwrap().clone(), self.live.get());
        let state = State {
            phase: view.phase,
            on: view.on.name,
            casting_picture: view.picture,
            sending: view.sending.map(|(quality, _)| quality.to_string()).unwrap_or_default(),
            reduced: view.sending.is_some_and(|(_, reduced)| reduced),
            message: view.message,
            pin: view.pin,
            picture: self.store.get(|s| s.picture),
            paused: now.paused,
            sound: now.sound,
            monitor: now.monitor,
            quality: now.quality,
            receivers: self.receivers(),
            monitors: system::monitors(),
            desktop: self.screens.state(),
            encoder: system::encoder_state(),
        };
        (self.on_event)(Event::State { state });
    }
}

struct Watching<'a> {
    shared: &'a Shared,
    receiver: String,
    worked: AtomicBool,
}

impl Watcher for Watching<'_> {
    fn connected(&self) {
        self.worked.store(true, SeqCst);
        self.shared.edit(|v| v.phase = Phase::Casting);
    }

    fn limit(&self, wanted: Quality) -> Option<Quality> {
        self.shared.limits.get(&self.receiver, wanted)
    }

    fn struggles(&self, wanted: Quality, now: Quality) {
        self.shared.limits.add(&self.receiver, wanted, now.step_down());
    }

    fn sending(&self, quality: Quality, reduced: bool) {
        self.shared.edit(|v| v.sending = Some((quality, reduced)));
    }
}
