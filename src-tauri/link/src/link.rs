//! Keeps this device findable and reachable, and does what the user asks.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::connection::{Connection, DEFAULT_PORT, Error, Hello, Message, clean_name};
use crate::discovery::{self, Answer, Found, discover, networks};
use crate::pairing::random;
use crate::stop::Stop;
use crate::store::Store;
use crate::system::computer_name;

const SEARCH_EVERY: Duration = Duration::from_secs(5);
const FORGET_AFTER: Duration = Duration::from_secs(20);
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(5);
const PIN_TIMEOUT: Duration = Duration::from_secs(120);

/// How long nobody new may ask to pair after the user said no, or someone kept guessing.
const PAIRING_REST: Duration = Duration::from_secs(30);

/// How long another device may keep a connection open without saying anything.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: usize = 16;

const MAX_TEXT: usize = 1_000_000;
const MAX_ITEMS: usize = 200;

/// What the user does.
#[derive(Debug, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum Command {
    /// Asks for the state and all items.
    State,
    /// Whether to look for devices, which is only worth it while the user sees them.
    Look {
        on: bool,
    },
    /// Without an ID, it's whatever has that address.
    Pair {
        id: String,
        name: String,
        address: String,
    },
    Pin {
        pin: String,
    },
    CancelPairing,
    Forget {
        id: String,
    },
    /// Whether others can find this device and pair with it.
    Visible {
        on: bool,
    },
    SendText {
        to: String,
        text: String,
    },
    RemoveItem {
        id: String,
    },
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum Event {
    State { state: State },
    /// All items, oldest first.
    Items { items: Vec<Item> },
    /// A new or changed one.
    Item { item: Item },
    /// The user paired with a device, or already had.
    Paired { id: String },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct State {
    /// What others see this device as.
    pub name: String,
    pub addresses: Vec<String>,
    pub visible: bool,
    /// Why others can't find or reach this device.
    pub problem: String,
    pub devices: Vec<DeviceState>,
    pub pairing: Option<PairingState>,
    /// Why the last pairing failed.
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DeviceState {
    pub id: String,
    pub name: String,
    pub address: String,
    /// Found on the network just now.
    pub here: bool,
    pub paired: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PairingState {
    pub name: String,
    #[serde(flatten)]
    pub step: PairingStep,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "step", rename_all = "camelCase")]
pub enum PairingStep {
    Connecting,
    /// The user has to type the PIN that the other device shows.
    Typing { wrong: bool },
    /// The user has to type this on the other device.
    Showing { pin: String },
}

/// Something sent or received.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Item {
    pub id: String,
    pub device: String,
    pub name: String,
    pub incoming: bool,
    /// Milliseconds since 1970.
    pub at: u64,
    pub text: String,
    #[serde(flatten)]
    pub status: Status,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Status {
    Sending,
    /// Arrived, at whichever side it was for.
    Done,
    Failed { reason: String },
}

pub struct Options {
    /// The file to keep pairings in.
    pub settings: PathBuf,
    /// Instead of the computer's name.
    pub name: Option<String>,
    /// Where to listen. Port 0 picks a free one.
    pub listen: SocketAddr,
    /// Whether to find others and be found.
    pub find: bool,
}

impl Options {
    pub fn new(settings: PathBuf) -> Options {
        Options { settings, name: None, listen: (Ipv4Addr::UNSPECIFIED, DEFAULT_PORT).into(), find: true }
    }
}

struct Pairing {
    state: PairingState,
    stop: Stop,
    typed: Option<Sender<u32>>,
}

#[derive(Default)]
struct View {
    pairing: Option<Pairing>,
    message: String,
    cannot_listen: String,
    cannot_be_found: String,
}

struct Shared {
    store: Store,
    options: Options,
    name: String,
    /// The one it got, or 0 while it can't listen.
    port: AtomicU16,
    view: Mutex<View>,
    seen: Mutex<HashMap<String, (Found, Instant)>>,
    items: Mutex<VecDeque<Item>>,
    looking: AtomicBool,
    pairing_rests_until: Mutex<Option<Instant>>,
    incoming: AtomicUsize,
    /// Everything that is going on, so that quitting can stop it.
    tasks: Mutex<HashMap<u64, Stop>>,
    next_task: AtomicU64,
    /// Stops answering when that has to change.
    answering: Mutex<Stop>,
    quit: Stop,
    on_event: Box<dyn Fn(Event) + Send + Sync>,
}

/// Runs until it's dropped.
pub struct Link {
    shared: Arc<Shared>,
    look: Sender<()>,
}

impl Link {
    /// The error is meant for the user.
    pub fn new(options: Options, on_event: impl Fn(Event) + Send + Sync + 'static) -> Result<Link, String> {
        let store =
            Store::open(&options.settings).map_err(|e| format!("The list of paired devices could not be opened: {e}"))?;
        let shared = Arc::new(Shared {
            store,
            name: clean_name(&options.name.clone().unwrap_or_else(computer_name)),
            options,
            port: AtomicU16::new(0),
            view: Mutex::default(),
            seen: Mutex::default(),
            items: Mutex::default(),
            looking: AtomicBool::new(false),
            pairing_rests_until: Mutex::default(),
            incoming: AtomicUsize::new(0),
            tasks: Mutex::default(),
            next_task: AtomicU64::new(0),
            answering: Mutex::default(),
            quit: Stop::default(),
            on_event: Box::new(on_event),
        });
        let (look, looks) = channel();
        let its = shared.clone();
        std::thread::spawn(move || its.listen());
        if shared.options.find {
            let its = shared.clone();
            std::thread::spawn(move || its.search(looks));
            let its = shared.clone();
            std::thread::spawn(move || its.be_found());
        }
        Ok(Link { shared, look })
    }

    /// Where it listens, or 0 if it doesn't.
    pub fn port(&self) -> u16 {
        self.shared.port.load(SeqCst)
    }

    pub fn obey(&self, command: Command) {
        let shared = &self.shared;
        match command {
            Command::State => {
                shared.send_state();
                let items = shared.items.lock().unwrap().iter().cloned().collect();
                (shared.on_event)(Event::Items { items });
            }
            Command::Look { on } => {
                shared.looking.store(on, SeqCst);
                let _ = self.look.send(());
            }
            Command::Pair { id, name, address } => {
                shared.run(move |shared, stop| shared.pair(Found { id, name, address }, &stop));
            }
            Command::Pin { pin } => {
                let Ok(pin) = pin.parse() else { return };
                if let Some(pairing) = &mut shared.view.lock().unwrap().pairing
                    && let Some(to) = pairing.typed.take()
                {
                    let _ = to.send(pin);
                }
            }
            Command::CancelPairing => {
                if let Some(pairing) = &shared.view.lock().unwrap().pairing {
                    if matches!(pairing.state.step, PairingStep::Showing { .. }) {
                        shared.rest_pairing();
                    }
                    pairing.stop.stop();
                }
            }
            Command::Forget { id } => shared.save(|s| drop(s.devices.remove(&id))),
            Command::Visible { on } => {
                shared.save(|s| s.visible = on);
                shared.answering.lock().unwrap().stop();
            }
            Command::SendText { to, text } => shared.start_text(to, text),
            Command::RemoveItem { id } => {
                shared.items.lock().unwrap().retain(|i| i.id != id || i.status == Status::Sending);
                let items = shared.items.lock().unwrap().iter().cloned().collect();
                (shared.on_event)(Event::Items { items });
            }
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.quit.stop();
        self.shared.answering.lock().unwrap().stop();
        self.shared.tasks.lock().unwrap().values().for_each(Stop::stop);
        // Wakes up the thread that listens.
        let ip = match self.shared.options.listen.ip() {
            IpAddr::V4(ip) if !ip.is_unspecified() => ip,
            _ => Ipv4Addr::LOCALHOST,
        };
        if self.port() != 0 {
            let _ = TcpStream::connect_timeout(&(ip, self.port()).into(), Duration::from_secs(1));
        }
    }
}

impl Shared {
    /// Does something in the background, which quitting stops.
    fn run(self: &Arc<Self>, work: impl FnOnce(&Arc<Shared>, Stop) + Send + 'static) {
        let (shared, stop) = (self.clone(), Stop::default());
        let number = self.next_task.fetch_add(1, SeqCst);
        self.tasks.lock().unwrap().insert(number, stop.clone());
        if self.quit.is_stopped() {
            stop.stop();
        }
        std::thread::spawn(move || {
            work(&shared, stop);
            shared.tasks.lock().unwrap().remove(&number);
        });
    }

    fn save(&self, edit: impl FnOnce(&mut crate::store::Saved)) {
        if let Err(e) = self.store.change(edit) {
            eprintln!("link: could not save: {e}");
            self.view.lock().unwrap().message = format!("That could not be saved: {e}");
        }
        self.send_state();
    }

    fn me(&self) -> Hello {
        Hello {
            id: self.store.get(|s| s.id.clone()),
            name: self.name.clone(),
            port: self.port.load(SeqCst),
            can: vec!["text".into()],
            ..Default::default()
        }
    }

    // Finding and being found

    /// Keeps the list of devices fresh while the user looks at it.
    fn search(&self, looks: Receiver<()>) {
        loop {
            if self.looking.load(SeqCst) {
                discover(Duration::from_secs(2), |f| self.saw(f));
                let mut seen = self.seen.lock().unwrap();
                let before = seen.len();
                seen.retain(|_, (_, at)| at.elapsed() < FORGET_AFTER);
                let fewer = seen.len() != before;
                drop(seen);
                if fewer {
                    self.send_state();
                }
                if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) = looks.recv_timeout(SEARCH_EVERY) {
                    return;
                }
            } else if looks.recv().is_err() {
                return;
            }
        }
    }

    fn saw(&self, found: Found) {
        if found.id == self.store.get(|s| s.id.clone()) {
            return;
        }
        let old = self.seen.lock().unwrap().insert(found.id.clone(), (found.clone(), Instant::now()));
        if old.is_none_or(|(old, _)| old != found) {
            self.send_state();
        }
    }

    fn be_found(&self) {
        while !self.quit.is_stopped() {
            let port = self.port.load(SeqCst);
            if port == 0 || !self.store.get(|s| s.visible) {
                self.quit.wait(Duration::from_millis(500));
                continue;
            }
            let stop = Stop::default();
            *self.answering.lock().unwrap() = stop.clone();
            // That may have changed just before.
            if self.quit.is_stopped() || !self.store.get(|s| s.visible) {
                continue;
            }
            self.edit(|v| v.cannot_be_found.clear());
            let who = Answer { id: self.store.get(|s| s.id.clone()), name: self.name.clone(), port };
            if let Err(e) = discovery::answer(&who, &stop) {
                eprintln!("link: can't be found: {e}");
                let text = "Other devices can't find this one by themselves. Type its address there instead.";
                self.edit(|v| v.cannot_be_found = text.into());
                stop.wait(TRY_AGAIN_AFTER);
            }
        }
    }

    // Answering others

    fn listen(self: &Arc<Self>) {
        while !self.quit.is_stopped() {
            let listener = TcpListener::bind(self.options.listen).and_then(|l| Ok((l.local_addr()?.port(), l)));
            let (port, listener) = match listener {
                Ok(listening) => listening,
                Err(e) => {
                    eprintln!("link: can't listen: {e}");
                    let port = self.options.listen.port();
                    let text = format!("Nothing can be received, as another program uses port {port}.");
                    self.edit(|v| v.cannot_listen = text);
                    self.quit.wait(TRY_AGAIN_AFTER);
                    continue;
                }
            };
            self.port.store(port, SeqCst);
            self.edit(|v| v.cannot_listen.clear());
            for stream in listener.incoming() {
                if self.quit.is_stopped() {
                    return;
                }
                match stream {
                    Ok(stream) => self.welcome(stream),
                    // Such as one that was gone already, or too many open files.
                    Err(e) => {
                        eprintln!("link: {e}");
                        self.quit.wait(Duration::from_millis(100));
                    }
                }
            }
        }
    }

    fn welcome(self: &Arc<Self>, stream: TcpStream) {
        if self.incoming.fetch_add(1, SeqCst) >= MAX_CONNECTIONS {
            self.incoming.fetch_sub(1, SeqCst);
            let _ = stream.shutdown(Shutdown::Both);
            return;
        }
        self.run(move |shared, stop| {
            if let Err(e) = shared.serve(stream, &stop) {
                eprintln!("link: a connection ended: {e}");
            }
            shared.incoming.fetch_sub(1, SeqCst);
        });
    }

    fn serve(self: &Arc<Self>, stream: TcpStream, stop: &Stop) -> Result<(), Error> {
        let mut c = Connection::answer(stream, self.me(), stop)?;
        let (id, name) = (c.peer.id.clone(), c.peer.name.clone());
        let key = self.store.get(|s| s.key_for(&id));
        let mut slot = None;
        let new_key = c.authenticate(key, |pin| {
            let step = PairingStep::Showing { pin: pin.into() };
            match &slot {
                None => slot = Some(self.may_pair(&name, step, stop)?),
                Some(_) => self.edit(|v| v.pairing.iter_mut().for_each(|p| p.state.step = step.clone())),
            }
            Ok(())
        });
        if let Err(Error::Rejected(_)) = &new_key
            && slot.is_some()
        {
            self.rest_pairing();
        }
        let address = match c.address() {
            Some(from) if c.peer.port != 0 => SocketAddr::new(from.ip(), c.peer.port).to_string(),
            _ => String::new(),
        };
        match new_key? {
            Some(key) => self.store.pair(&id, &name, &address, &key)?,
            None => self.store.met(&id, &name, &address),
        }
        drop(slot);
        self.send_state();
        // Until the other side hangs up, or says nothing for a while.
        while let Ok(message) = c.receive(IDLE_TIMEOUT) {
            if let Message::Text { id: item, text } = message {
                self.got_text(&id, &name, &item, text);
                c.send(&Message::Received { id: item })?;
            }
        }
        Ok(())
    }

    /// Lets a new device pair, unless now isn't the time.
    fn may_pair(self: &Arc<Self>, name: &str, step: PairingStep, stop: &Stop) -> Result<Slot, Error> {
        let rests = self.pairing_rests_until.lock().unwrap().is_some_and(|until| Instant::now() < until);
        if rests || !self.store.get(|s| s.visible) {
            return Err(Error::Rejected(format!("{} doesn't accept new devices right now.", self.name)));
        }
        self.take_slot(name, step, stop)
            .ok_or_else(|| Error::Rejected(format!("{} is already pairing. Try again in a moment.", self.name)))
    }

    fn rest_pairing(&self) {
        *self.pairing_rests_until.lock().unwrap() = Some(Instant::now() + PAIRING_REST);
    }

    fn got_text(&self, device: &str, name: &str, id: &str, text: String) {
        let id = format!("{device}:{id}");
        // The confirmation may have got lost, so that it was sent again.
        if self.items.lock().unwrap().iter().any(|i| i.id == id) {
            return;
        }
        let (device, name) = (device.into(), name.into());
        self.add(Item { id, device, name, incoming: true, at: now(), text, status: Status::Done });
    }

    // Pairing

    /// Only one device pairs at a time, as the user can only look at one PIN.
    fn take_slot(self: &Arc<Self>, name: &str, step: PairingStep, stop: &Stop) -> Option<Slot> {
        let mut view = self.view.lock().unwrap();
        if view.pairing.is_some() {
            return None;
        }
        let state = PairingState { name: name.into(), step };
        view.pairing = Some(Pairing { state, stop: stop.clone(), typed: None });
        view.message.clear();
        drop(view);
        self.send_state();
        Some(Slot(self.clone()))
    }

    fn pair(self: &Arc<Self>, with: Found, stop: &Stop) {
        let Some(slot) = self.take_slot(&with.name, PairingStep::Connecting, stop) else { return };
        let result = self.pair_with(&with, stop);
        let message = match &result {
            _ if stop.is_stopped() => String::new(),
            Ok(_) => String::new(),
            Err(Error::Rejected(text)) => text.clone(),
            Err(Error::Broken(text)) => {
                eprintln!("link: could not pair: {text}");
                format!("Could not pair with {}. Check that Isaac Utils is open there, on the same network.", with.name)
            }
        };
        self.view.lock().unwrap().message = message;
        drop(slot);
        if let Ok(id) = result {
            (self.on_event)(Event::Paired { id });
        }
    }

    fn pair_with(&self, with: &Found, stop: &Stop) -> Result<String, Error> {
        let mut c = self.call(&with.id, &[with.address.clone()], stop)?;
        let (id, name) = (c.peer.id.clone(), c.peer.name.clone());
        self.edit(|v| v.pairing.iter_mut().for_each(|p| p.state.name = name.clone()));
        let address = c.address().map(|a| a.to_string()).unwrap_or_default();
        if let Some(key) = self.store.get(|s| s.key_for(&id))
            && c.prove(&key)?
        {
            self.store.met(&id, &name, &address);
            return Ok(id);
        }
        let key = c.pair(|wrong, check_open| self.ask_pin(&name, wrong, stop, check_open))?;
        self.store.pair(&id, &name, &address, &key)?;
        Ok(id)
    }

    fn ask_pin(
        &self,
        name: &str,
        wrong: bool,
        stop: &Stop,
        check_open: &mut dyn FnMut() -> Result<(), Error>,
    ) -> Result<u32, Error> {
        let (to, typed) = channel();
        self.edit(|v| {
            if let Some(pairing) = &mut v.pairing {
                (pairing.state.step, pairing.typed) = (PairingStep::Typing { wrong }, Some(to));
            }
        });
        let since = Instant::now();
        loop {
            if let Ok(pin) = typed.recv_timeout(Duration::from_millis(50)) {
                return Ok(pin);
            }
            if stop.is_stopped() {
                return Err(Error::Broken("stopped".into()));
            }
            if since.elapsed() > PIN_TIMEOUT {
                return Err(Error::Rejected(format!("Nobody typed the PIN. Pair with {name} again to get a new one.")));
            }
            check_open()?;
        }
    }

    /// Connects to the first address that works. With an ID, it has to be that device.
    fn call(&self, id: &str, addresses: &[String], stop: &Stop) -> Result<Connection, Error> {
        let mut last = Error::Broken("it has no address".into());
        for address in addresses.iter().filter(|a| !a.is_empty()) {
            match Connection::call(address, self.me(), stop) {
                Ok(c) if id.is_empty() || c.peer.id == id => return Ok(c),
                Ok(_) => last = Error::Broken("another device has that address now".into()),
                Err(e) if stop.is_stopped() => return Err(e),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    // Sending

    fn start_text(self: &Arc<Self>, to: String, text: String) {
        let name = self.store.get(|s| s.devices.get(&to).map(|d| d.name.clone())).unwrap_or_default();
        let id = hex::encode(random::<8>());
        let mut item = Item { id, device: to, name, incoming: false, at: now(), text, status: Status::Sending };
        if item.text.len() > MAX_TEXT {
            // Not kept, as it would only be in the way.
            item.text = crate::connection::shorten(&item.text, 200).into();
            item.status = Status::Failed { reason: "That's too long to send as text.".into() };
            return self.add(item);
        }
        self.add(item.clone());
        self.run(move |shared, stop| {
            let status = match shared.send_text(&item, &stop) {
                Ok(()) => Status::Done,
                Err(Error::Rejected(reason)) => Status::Failed { reason },
                Err(Error::Broken(text)) => {
                    eprintln!("link: could not send: {text}");
                    Status::Failed { reason: format!("{} can't be reached.", item.name) }
                }
            };
            shared.add(Item { status, ..item });
        });
    }

    fn send_text(&self, item: &Item, stop: &Stop) -> Result<(), Error> {
        let mut c = self.reach(&item.device, &item.name, stop)?;
        if !c.peer.can.iter().any(|can| can == "text") {
            return Err(Error::Rejected(format!("{} can't receive text.", item.name)));
        }
        c.send(&Message::Text { id: item.id.clone(), text: item.text.clone() })?;
        let since = Instant::now();
        while since.elapsed() < CONFIRM_TIMEOUT {
            if c.receive(CONFIRM_TIMEOUT)? == (Message::Received { id: item.id.clone() }) {
                return Ok(());
            }
        }
        Err(Error::Broken("it didn't confirm".into()))
    }

    /// Connects to a paired device, wherever it is now.
    fn reach(&self, id: &str, name: &str, stop: &Stop) -> Result<Connection, Error> {
        let again = || Error::Rejected(format!("{name} isn't paired with this device any more. Pair them again."));
        let (key, saved) = self
            .store
            .get(|s| Some((s.key_for(id)?, s.devices.get(id)?.address.clone())))
            .ok_or_else(again)?;
        let seen = || self.seen.lock().unwrap().get(id).map(|(f, _)| f.address.clone());
        let mut addresses: Vec<_> = seen().into_iter().chain([saved]).collect();
        addresses.dedup();
        let mut c = self.call(id, &addresses, stop);
        if let Err(Error::Broken(_)) = &c
            && self.options.find
            && !stop.is_stopped()
        {
            // It may have a new address since.
            discover(Duration::from_secs(2), |f| self.saw(f));
            if let Some(new) = seen().filter(|a| !addresses.contains(a)) {
                c = self.call(id, &[new], stop);
            }
        }
        let mut c = c?;
        if !c.prove(&key)? {
            return Err(again());
        }
        self.store.met(id, &c.peer.name, &c.address().map(|a| a.to_string()).unwrap_or_default());
        Ok(c)
    }

    // Telling the user

    /// Adds an item, or replaces the one with the same ID.
    fn add(&self, item: Item) {
        let mut items = self.items.lock().unwrap();
        match items.iter_mut().find(|i| i.id == item.id) {
            Some(old) => *old = item.clone(),
            None => items.push_back(item.clone()),
        }
        if items.len() > MAX_ITEMS {
            items.pop_front();
        }
        drop(items);
        (self.on_event)(Event::Item { item });
    }

    fn edit(&self, edit: impl FnOnce(&mut View)) {
        edit(&mut self.view.lock().unwrap());
        self.send_state();
    }

    /// The ones on the network, and then the other paired ones.
    fn devices(&self) -> Vec<DeviceState> {
        let mut all: BTreeMap<_, _> = self.store.get(|s| {
            let state = |(id, d): (&String, &crate::store::Device)| {
                let (name, address) = (d.name.clone(), d.address.clone());
                (id.clone(), DeviceState { id: id.clone(), name, address, here: false, paired: true })
            };
            s.devices.iter().map(state).collect()
        });
        for (id, (f, _)) in &*self.seen.lock().unwrap() {
            let Found { id, name, address } = Found { id: id.clone(), ..f.clone() };
            let paired = all.contains_key(&id);
            all.insert(id.clone(), DeviceState { id, name, address, here: true, paired });
        }
        let mut all: Vec<_> = all.into_values().collect();
        all.sort_by(|a, b| (!a.paired, !a.here, &a.name, &a.id).cmp(&(!b.paired, !b.here, &b.name, &b.id)));
        all
    }

    fn send_state(&self) {
        let visible = self.store.get(|s| s.visible);
        let usable = networks().into_iter().map(|n| n.ip).filter(|ip| !ip.is_link_local());
        let addresses = usable.map(|ip| ip.to_string()).collect();
        // Sent while nobody can change it, so that an older state never arrives after a newer one.
        let view = self.view.lock().unwrap();
        let devices = self.devices();
        let problem = [&view.cannot_listen, &view.cannot_be_found].into_iter().find(|p| !p.is_empty());
        let state = State {
            name: self.name.clone(),
            addresses,
            visible,
            problem: problem.cloned().unwrap_or_default(),
            devices,
            pairing: view.pairing.as_ref().map(|p| p.state.clone()),
            message: view.message.clone(),
        };
        (self.on_event)(Event::State { state });
    }
}

/// Holds the place of the device that is pairing.
struct Slot(Arc<Shared>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.edit(|v| v.pairing = None);
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or_default()
}
