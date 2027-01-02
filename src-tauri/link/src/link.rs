//! Keeps this device findable and reachable, and does what the user asks.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{ErrorKind, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::connection::{Connection, DEFAULT_PORT, Error, Hello, Message, clean_name, shorten};
use crate::discovery::{self, Answer, Found, discover, networks};
use crate::files::{About, Inbox, Listing, Offer, describe, top_name};
use crate::pairing::random;
use crate::stop::Stop;
use crate::store::Store;
use crate::system::{computer_name, create_private, free_space, lock, unlock};
use crate::transfer::{self, PATIENCE, Trouble};
use crate::{CAMERA, FILES, TEXT};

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

/// How long to wait before looking again for a device that is away. It gets longer each time.
const RETRY_FIRST: Duration = Duration::from_secs(2);
const RETRY_LAST: Duration = Duration::from_secs(30);

const MAX_TEXT: usize = 1_000_000;
const MAX_ITEMS: usize = 200;
const MAX_PICTURE: u64 = 100_000_000;

/// How long received pictures are kept.
const KEEP_PICTURES: Duration = Duration::from_secs(24 * 60 * 60);

/// How many names of files the user sees.
const MAX_NAMES: usize = 3;
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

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
    /// Files and folders, which are sent together.
    SendFiles {
        to: String,
        paths: Vec<PathBuf>,
    },
    /// Asks the user of a phone to take a picture.
    AskPicture {
        to: String,
    },
    /// Takes the files that a device wants to send.
    Accept {
        id: String,
    },
    /// Stops sending or receiving something, or doesn't accept it.
    Cancel {
        id: String,
    },
    /// Sends something that didn't arrive once more.
    Again {
        id: String,
    },
    RemoveItem {
        id: String,
    },
    /// Whether a device's files arrive without asking.
    AlwaysAccept {
        id: String,
        on: bool,
    },
    /// Where received files go. Nothing means the usual folder.
    Folder {
        path: Option<PathBuf>,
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
    /// How many bytes of an item's files were sent or received so far.
    Progress { id: String, done: u64 },
    /// A phone shows the question for a picture, or there is a problem, which is meant for the user.
    AskedPicture { name: String, problem: Option<String> },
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
    /// Where received files go.
    pub folder: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceState {
    pub id: String,
    pub name: String,
    pub address: String,
    /// Found on the network just now.
    pub here: bool,
    pub paired: bool,
    pub always_accept: bool,
    /// Can be asked for a picture.
    pub camera: bool,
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
    #[serde(flatten)]
    pub content: Content,
    #[serde(flatten)]
    pub status: Status,
    /// What to send again if it fails.
    #[serde(skip)]
    paths: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Content {
    Text {
        text: String,
    },
    Files {
        /// Of the first few files and folders that were chosen.
        names: Vec<String>,
        /// How many were chosen.
        chosen: usize,
        /// Including those in folders.
        files: usize,
        size: u64,
        done: u64,
        /// The first one, once it's received.
        saved: Option<PathBuf>,
        /// It's one picture for the clipboard.
        #[serde(default)]
        picture: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Status {
    /// Looking up what to send, or connecting.
    Starting,
    /// The other side has to accept it.
    Waiting,
    /// This user has to accept it.
    Asking,
    Moving,
    /// It carries on once the other device is back.
    Paused,
    /// Arrived, at whichever side it was for.
    Done,
    Failed { reason: String },
    /// By this user.
    Cancelled,
}

impl Status {
    fn is_final(&self) -> bool {
        matches!(self, Status::Done | Status::Failed { .. } | Status::Cancelled)
    }
}

pub struct Options {
    /// The file to keep pairings in.
    pub settings: PathBuf,
    /// Where received files go, unless the user picks another folder.
    pub downloads: PathBuf,
    /// Where received pictures are kept for a day.
    pub pictures: PathBuf,
    /// Instead of the computer's name.
    pub name: Option<String>,
    /// Where to listen. Port 0 picks a free one.
    pub listen: SocketAddr,
    /// Whether to find others and be found.
    pub find: bool,
}

impl Options {
    pub fn new(settings: PathBuf, downloads: PathBuf, pictures: PathBuf) -> Options {
        let listen = (Ipv4Addr::UNSPECIFIED, DEFAULT_PORT).into();
        Options { settings, downloads, pictures, name: None, listen, find: true }
    }
}

/// Something to send that hasn't arrived yet, as it's kept for after a restart.
#[derive(Clone, Serialize, Deserialize)]
struct Unsent {
    id: String,
    device: String,
    name: String,
    at: u64,
    content: Content,
    paths: Vec<PathBuf>,
}

/// Something that is being sent or received.
#[derive(Default)]
struct Transfer {
    stop: Stop,
    accepted: bool,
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
    store: Arc<Store>,
    options: Options,
    name: String,
    /// The one it got, or 0 while it can't listen.
    port: AtomicU16,
    view: Mutex<View>,
    seen: Mutex<HashMap<String, (Found, Instant)>>,
    /// Changes are sent while this is locked, so that they arrive in order.
    items: Mutex<VecDeque<Item>>,
    unsent: Mutex<Vec<Unsent>>,
    /// When each device last showed up.
    back: Mutex<HashMap<String, Instant>>,
    /// By the ID of the item.
    transfers: Mutex<HashMap<String, Transfer>>,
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
            store: Arc::new(store),
            name: clean_name(&options.name.clone().unwrap_or_else(computer_name)),
            options,
            port: AtomicU16::new(0),
            view: Mutex::default(),
            seen: Mutex::default(),
            items: Mutex::default(),
            transfers: Mutex::default(),
            unsent: Mutex::default(),
            back: Mutex::default(),
            looking: AtomicBool::new(false),
            pairing_rests_until: Mutex::default(),
            incoming: AtomicUsize::new(0),
            tasks: Mutex::default(),
            next_task: AtomicU64::new(0),
            answering: Mutex::default(),
            quit: Stop::default(),
            on_event: Box::new(on_event),
        });
        shared.restore();
        shared.tidy_pictures();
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

    /// The devices that are paired, for a cast to use as well.
    pub fn store(&self) -> Arc<Store> {
        self.shared.store.clone()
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
                shared.send_items();
            }
            Command::Look { on } => {
                shared.looking.store(on, SeqCst);
                let _ = self.look.send(());
            }
            Command::Pair { id, name, address } => {
                let with = Found { id, name, address, can: Vec::new() };
                shared.run(move |shared, stop| shared.pair(with, &stop));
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
            Command::SendText { to, text } => shared.start(to, Content::Text { text }, Vec::new()),
            Command::SendFiles { to, paths } if !paths.is_empty() => {
                let names = paths.iter().take(MAX_NAMES).map(|p| top_name(p)).collect();
                let content = Content::Files { names, chosen: paths.len(), files: 0, size: 0, done: 0, saved: None, picture: false };
                shared.start(to, content, paths);
            }
            Command::SendFiles { .. } => {}
            Command::AskPicture { to } => shared.run(move |shared, stop| {
                let name = shared.store.get(|s| s.devices.get(&to).map(|d| d.name.clone())).unwrap_or_default();
                let problem = match shared.ask_picture(&to, &name, &stop) {
                    Ok(()) => None,
                    Err(Error::Rejected(why)) => Some(why),
                    Err(Error::Broken(why)) => {
                        eprintln!("link: could not ask for a picture: {why}");
                        Some(format!(
                            "{name} can't be reached. Open Isaac Utils there, or turn on that computers can ask for pictures."
                        ))
                    }
                };
                (shared.on_event)(Event::AskedPicture { name, problem });
            }),
            Command::Accept { id } => {
                if let Some(transfer) = shared.transfers.lock().unwrap().get_mut(&id) {
                    transfer.accepted = true;
                }
            }
            Command::Cancel { id } => {
                if let Some(transfer) = shared.transfers.lock().unwrap().get(&id) {
                    transfer.stop.stop();
                }
                let waits = shared.items.lock().unwrap().iter().any(|i| i.id == id && i.status == Status::Paused);
                shared.settle(&id, Status::Cancelled, None);
                if waits && let Some(notes) = shared.notes(&id) {
                    Inbox::forget(&notes);
                }
            }
            Command::Again { id } => {
                let mut items = shared.items.lock().unwrap();
                let failed = |i: &Item| i.id == id && !i.incoming && i.status.is_final() && i.status != Status::Done;
                let Some(item) = items.iter().position(failed).and_then(|at| items.remove(at)) else { return };
                drop(items);
                shared.send_items();
                shared.start(item.device, item.content, item.paths);
            }
            Command::AlwaysAccept { id, on } => {
                shared.save(|s| s.devices.get_mut(&id).into_iter().for_each(|d| d.always_accept = on));
            }
            Command::Folder { path } => shared.save(|s| s.folder = path),
            Command::RemoveItem { id } => {
                shared.items.lock().unwrap().retain(|i| i.id != id || !i.status.is_final());
                shared.send_items();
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
        Hello::of_computer(&self.store, &self.name, self.port.load(SeqCst))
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
        if old.as_ref().is_none_or(|(old, at)| *old != found || at.elapsed() > FORGET_AFTER) {
            self.is_back(&found.id);
        }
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
            let Hello { id, name, can, .. } = self.me();
            let who = Answer { id, name, port, can };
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
            Some(key) => self.store.pair(&c.peer, &address, &key)?,
            None => self.store.met(&c.peer, &address),
        }
        drop(slot);
        self.send_state();
        self.is_back(&id);
        // Until the other side hangs up, or says nothing for a while.
        while let Ok(message) = c.receive(IDLE_TIMEOUT) {
            match message {
                Message::Text { id: item, text } => {
                    self.got_text(&id, &name, &item, text);
                    c.send(&Message::Received { id: item })?;
                }
                Message::Files { id: item, files, folders, picture } => {
                    if !self.got_files(&mut c, &item, &Offer { files, folders, picture }, stop) {
                        return Ok(());
                    }
                }
                _ => {}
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
        let content = Content::Text { text };
        let status = Status::Done;
        self.add(Item { id, device, name, incoming: true, at: now(), content, status, paths: Vec::new() });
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
            self.is_back(&id);
            (self.on_event)(Event::Paired { id });
        }
    }

    fn pair_with(&self, with: &Found, stop: &Stop) -> Result<String, Error> {
        let mut c = self.call(&with.id, &[with.address.clone()], stop)?;
        let (id, name) = (c.peer.id.clone(), c.peer.name.clone());
        self.edit(|v| v.pairing.iter_mut().for_each(|p| p.state.name = name.clone()));
        if !exchanges(&c.peer.can) {
            return Err(Error::Rejected(format!("{name} can only show casts for now. Pair with it on the Cast page.")));
        }
        let address = c.address().map(|a| a.to_string()).unwrap_or_default();
        if let Some(key) = self.store.get(|s| s.key_for(&id))
            && c.prove(&key)?
        {
            self.store.met(&c.peer, &address);
            return Ok(id);
        }
        let key = c.pair(|wrong, check_open| self.ask_pin(&name, wrong, stop, check_open))?;
        self.store.pair(&c.peer, &address, &key)?;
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

    fn start(self: &Arc<Self>, to: String, content: Content, paths: Vec<PathBuf>) {
        let name = self.store.get(|s| s.devices.get(&to).map(|d| d.name.clone())).unwrap_or_default();
        let id = hex::encode(random::<8>());
        let status = Status::Starting;
        let mut item = Item { id, device: to, name, incoming: false, at: now(), content, status, paths };
        if let Content::Text { text } = &mut item.content
            && text.len() > MAX_TEXT
        {
            // Not kept, as it would only be in the way.
            *text = shorten(text, 200).into();
            item.status = Status::Failed { reason: "That's too long to send as text.".into() };
            return self.add(item);
        }
        self.add(item.clone());
        self.work(item);
    }

    /// Sends an item, however long it takes until the device is there.
    fn work(self: &Arc<Self>, item: Item) {
        self.run(move |shared, stop| {
            shared.transfers.lock().unwrap().insert(item.id.clone(), Transfer { stop: stop.clone(), accepted: true });
            // The user may have been faster.
            if shared.items.lock().unwrap().iter().any(|i| i.id == item.id && i.status.is_final()) {
                stop.stop();
            }
            let Item { id, device, name, at, content, paths, .. } = item.clone();
            shared.keep_unsent(|all| {
                if all.iter().all(|u| u.id != id) {
                    all.push(Unsent { id, device, name, at, content, paths });
                }
            });
            let mut pause = RETRY_FIRST;
            let result = loop {
                let since = Instant::now();
                let result = match &item.content {
                    Content::Text { text } => shared.send_text(&item, text, &stop),
                    Content::Files { .. } => shared.send_files(&item, &stop),
                };
                match &result {
                    Err(Trouble::Connection(Error::Broken(text))) if !stop.is_stopped() => {
                        eprintln!("link: could not send, and will try again: {text}");
                    }
                    _ => break result,
                }
                shared.change(&item.id, |i| i.status = Status::Paused);
                if since.elapsed() > RETRY_LAST {
                    pause = RETRY_FIRST;
                }
                shared.wait_for(&item.device, since, pause, &stop);
                pause = (pause * 2).min(RETRY_LAST);
            };
            shared.transfers.lock().unwrap().remove(&item.id);
            if result.is_err() && shared.quit.is_stopped() {
                return; // It carries on after the next start.
            }
            shared.keep_unsent(|all| all.retain(|u| u.id != item.id));
            shared.settle(&item.id, result.map_or_else(|why| why_not(why, &item.name), |()| Status::Done), None);
        });
    }

    fn is_back(&self, device: &str) {
        self.back.lock().unwrap().insert(device.into(), Instant::now());
    }

    /// Waits for `how_long`, or until the device shows up.
    fn wait_for(&self, device: &str, since: Instant, how_long: Duration, stop: &Stop) {
        let begin = Instant::now();
        while begin.elapsed() < how_long && !stop.wait(Duration::from_millis(500)) {
            if self.back.lock().unwrap().get(device).is_some_and(|at| *at > since) {
                return;
            }
        }
    }

    // What outlasts a restart

    fn unsent_file(&self) -> PathBuf {
        self.options.settings.with_file_name("unsent.json")
    }

    /// Where the notes about a received item are, if it can have any.
    fn notes(&self, id: &str) -> Option<PathBuf> {
        let (device, sent) = id.split_once(':')?;
        let is_safe = |s: &str| (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit());
        let folder = self.options.settings.with_file_name("receiving");
        (is_safe(device) && is_safe(sent)).then(|| folder.join(format!("{device}-{sent}.log")))
    }

    fn keep_unsent(&self, edit: impl FnOnce(&mut Vec<Unsent>)) {
        let mut all = self.unsent.lock().unwrap();
        edit(&mut all);
        let path = self.unsent_file();
        let new = path.with_extension("json.new");
        let write = || {
            let data = lock(&serde_json::to_vec(&*all)?)?;
            let mut file = create_private(&new)?;
            file.write_all(&data)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&new, &path)
        };
        if let Err(e) = write() {
            eprintln!("link: could not keep what is still to send: {e}");
        }
    }

    /// Shows what was going on before a restart, and carries on with it.
    fn restore(self: &Arc<Self>) {
        let folder = self.options.settings.with_file_name("receiving");
        for entry in folder.read_dir().into_iter().flatten().flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            let id = name.to_str().and_then(|n| n.strip_suffix(".log")).map(|n| n.replacen('-', ":", 1));
            let Some(id) = id.filter(|id| self.notes(id).is_some_and(|p| p == path)) else { continue };
            match Inbox::look(&path) {
                Ok((About { name, at }, offer, had)) => {
                    let mut content = describe_offer(&offer);
                    if let Content::Files { done, .. } = &mut content {
                        *done = had;
                    }
                    let device = id.split(':').next().unwrap_or_default().into();
                    let status = Status::Paused;
                    self.add(Item { id, device, name, incoming: true, at, content, status, paths: Vec::new() });
                }
                Err(e) => {
                    eprintln!("link: could not carry on with something received: {e}");
                    Inbox::forget(&path);
                }
            }
        }
        let unsent = match std::fs::read(self.unsent_file()) {
            Ok(data) => unlock(&data).and_then(|data| Ok(serde_json::from_slice::<Vec<Unsent>>(&data)?)),
            Err(e) if e.kind() == ErrorKind::NotFound => return,
            Err(e) => Err(e),
        };
        let unsent = unsent.unwrap_or_else(|e| {
            eprintln!("link: could not read what was still to send: {e}");
            Vec::new()
        });
        *self.unsent.lock().unwrap() = unsent.clone();
        for Unsent { id, device, name, at, content, paths } in unsent {
            let item = Item { id, device, name, incoming: false, at, content, status: Status::Paused, paths };
            self.add(item.clone());
            self.work(item);
        }
        self.items.lock().unwrap().make_contiguous().sort_by_key(|i| i.at);
    }

    fn send_text(&self, item: &Item, text: &str, stop: &Stop) -> Result<(), Trouble> {
        let mut c = self.reach(item, TEXT, stop)?;
        self.change(&item.id, |i| i.status = Status::Moving);
        c.send(&Message::Text { id: item.id.clone(), text: text.into() })?;
        let since = Instant::now();
        while since.elapsed() < CONFIRM_TIMEOUT {
            if c.receive(CONFIRM_TIMEOUT)? == (Message::Received { id: item.id.clone() }) {
                return Ok(());
            }
        }
        Err(Error::Broken("it didn't confirm".into()).into())
    }

    /// Returns once the phone shows the question.
    fn ask_picture(&self, to: &str, name: &str, stop: &Stop) -> Result<(), Error> {
        let mut c = self.connect(to, name, stop)?;
        if !c.peer.can(CAMERA) {
            return Err(Error::Rejected(format!("{name} can't take pictures for this computer.")));
        }
        let id = hex::encode(random::<8>());
        c.send(&Message::AskPicture { id: id.clone() })?;
        let since = Instant::now();
        while since.elapsed() < CONFIRM_TIMEOUT {
            match c.receive(CONFIRM_TIMEOUT)? {
                Message::Received { id: its } if its == id => return Ok(()),
                Message::Ended { reason, .. } => {
                    return Err(Error::Rejected(shorten(&reason.replace(char::is_control, " "), 500).into()));
                }
                _ => {}
            }
        }
        Err(Error::Broken("it didn't confirm".into()))
    }

    fn send_files(&self, item: &Item, stop: &Stop) -> Result<(), Trouble> {
        // Again each time, as something may have changed since.
        let listing =
            Listing::new(&item.paths, &|| !stop.is_stopped()).map_err(|why| Trouble::Here(why, String::new()))?;
        let (count, total) = (listing.files.len(), listing.size());
        self.change(&item.id, |i| {
            if let Content::Files { files, size, .. } = &mut i.content {
                (*files, *size) = (count, total);
            }
        });
        let mut c = self.reach(item, FILES, stop)?;
        c.allow(PATIENCE)?;
        self.change(&item.id, |i| i.status = Status::Waiting);
        let mut progress = self.progress(&item.id);
        let result = transfer::send(&mut c, &item.id, &listing, &self.name, stop, &mut progress);
        if let Err(why) = &result {
            transfer::end(&mut c, &item.id, why, &self.name, self.is_cancelled(stop));
        }
        result
    }

    /// Whether the user stopped it, and not just the app.
    fn is_cancelled(&self, stop: &Stop) -> bool {
        stop.is_stopped() && !self.quit.is_stopped()
    }

    /// Takes how many bytes were moved, and tells the user now and then. The first time, it has just begun.
    fn progress<'a>(&'a self, id: &'a str) -> impl FnMut(u64) + 'a {
        let mut last: Option<Instant> = None;
        move |moved| {
            if last.is_none() {
                self.change(id, |i| i.status = Status::Moving);
            } else if last.is_some_and(|last| last.elapsed() < PROGRESS_EVERY) {
                return;
            }
            last = Some(Instant::now());
            let mut items = self.items.lock().unwrap();
            if let Some(item) = items.iter_mut().find(|i| i.id == id)
                && let Content::Files { done, .. } = &mut item.content
            {
                *done = moved;
            }
            (self.on_event)(Event::Progress { id: id.into(), done: moved });
        }
    }

    // Receiving files

    /// The folder for received files, and whether the user picked it.
    fn folder(&self) -> (PathBuf, bool) {
        match self.store.get(|s| s.folder.clone()) {
            Some(folder) => (folder, true),
            None => (self.options.downloads.clone(), false),
        }
    }

    /// Returns whether the connection can still be used.
    fn got_files(&self, c: &mut Connection, sent_id: &str, offer: &Offer, stop: &Stop) -> bool {
        let (device, name) = (c.peer.id.clone(), c.peer.name.clone());
        let id = format!("{device}:{sent_id}");
        let Some(notes) = self.notes(&id) else { return false };
        // It's the same one again if the connection broke.
        let before = self.items.lock().unwrap().iter().find(|i| i.id == id).map(|i| (i.status.clone(), i.at));
        match &before {
            Some((Status::Done, _)) => return c.send(&Message::Received { id: sent_id.into() }).is_ok(),
            Some((Status::Cancelled, _)) => {
                let why = Trouble::Here(String::new(), String::new());
                transfer::end(c, sent_id, &why, &self.name, true);
                return false;
            }
            _ => {}
        }
        // Pictures never end up among the user's files, so they don't ask.
        if offer.picture && (offer.files.len() != 1 || !offer.folders.is_empty() || offer.size() > MAX_PICTURE) {
            let why = Trouble::Here(String::new(), format!("{} can't take this as a picture.", self.name));
            transfer::end(c, sent_id, &why, &self.name, false);
            return false;
        }
        let accepted = offer.picture || self.store.get(|s| s.devices.get(&device).is_some_and(|d| d.always_accept));
        {
            let mut transfers = self.transfers.lock().unwrap();
            // The old connection may not have noticed yet that it's broken. The sender tries again in a moment.
            if transfers.contains_key(&id) {
                return false;
            }
            transfers.insert(id.clone(), Transfer { stop: stop.clone(), accepted });
        }
        let resumed = if notes.exists() {
            Inbox::resume(&notes, offer).inspect_err(|e| eprintln!("link: starting over: {e}")).ok()
        } else {
            None
        };
        let status = if accepted || resumed.is_some() { Status::Starting } else { Status::Asking };
        let mut content = describe_offer(offer);
        if let (Content::Files { done, .. }, Some(inbox)) = (&mut content, &resumed) {
            *done = inbox.already(offer);
        }
        let at = before.map_or_else(now, |(_, at)| at);
        let item =
            Item { id: id.clone(), device, name: name.clone(), incoming: true, at, content, status, paths: Vec::new() };
        self.add(item);
        let mut inbox = resumed;
        let result = self.take_files(c, &id, sent_id, offer, &mut inbox, About { name: name.clone(), at }, stop);
        let cancelled = self.is_cancelled(stop);
        if let Err(why) = &result {
            transfer::end(c, sent_id, why, &self.name, cancelled);
        }
        let goes_on = matches!(&result, Err(Trouble::Connection(Error::Broken(_))))
            && !cancelled
            && inbox.as_mut().is_some_and(Inbox::keep);
        let saved = inbox.as_mut().and_then(|i| i.saved.first().cloned());
        drop(inbox);
        self.transfers.lock().unwrap().remove(&id);
        match &result {
            Err(Trouble::Connection(Error::Broken(text))) if goes_on => {
                eprintln!("link: waiting to carry on receiving: {text}");
                self.change(&id, |i| i.status = Status::Paused);
            }
            _ => {}
        }
        let worked = result.is_ok();
        match result {
            Ok(()) => {
                self.settle(&id, Status::Done, saved);
                // Only now, as this is when the sender forgets about it.
                return c.send(&Message::Received { id: sent_id.into() }).is_ok();
            }
            Err(_) if goes_on => {}
            Err(why) => self.settle(&id, why_not(why, &name), None),
        }
        worked
    }

    #[allow(clippy::too_many_arguments)]
    fn take_files(
        &self,
        c: &mut Connection,
        id: &str,
        sent_id: &str,
        offer: &Offer,
        inbox: &mut Option<Inbox>,
        about: About,
        stop: &Stop,
    ) -> Result<(), Trouble> {
        c.allow(PATIENCE)?;
        let resumes = inbox.is_some();
        let accepted = || {
            let accepted = self.transfers.lock().unwrap().get(id).is_some_and(|t| t.accepted);
            (accepted || resumes).then_some(())
        };
        transfer::wait(c, stop, accepted, |_| None)?;
        let inbox = match inbox {
            Some(inbox) => inbox,
            None => {
                let folder = self.ready_folder(offer)?;
                let notes = self.notes(id).unwrap_or_default();
                let new = Inbox::new(&folder, offer, about, &notes).map_err(|e| {
                    let why = describe(&e);
                    let there = format!("{} could not save it: {why}", self.name);
                    Trouble::Here(format!("Could not save it: {why}"), there)
                })?;
                inbox.insert(new)
            }
        };
        transfer::receive(c, sent_id, offer, inbox, &self.name, stop, self.progress(id))
    }

    /// The folder for received files, with enough space for them.
    fn ready_folder(&self, offer: &Offer) -> Result<PathBuf, Trouble> {
        let (folder, picked) = if offer.picture {
            self.tidy_pictures();
            (self.options.pictures.clone(), false)
        } else {
            self.folder()
        };
        // A chosen one that is gone may be on a disk that isn't plugged in. Making it again would hide that.
        let ready = if picked { folder.read_dir().map(drop) } else { std::fs::create_dir_all(&folder) };
        let free = ready.and_then(|()| free_space(&folder)).map_err(|e| {
            let here = format!("Could not save it in {}: {}", folder.display(), describe(&e));
            Trouble::Here(here, format!("{} has no folder to save it in.", self.name))
        })?;
        if free < offer.size() {
            let there = format!("{} doesn't have enough free space.", self.name);
            return Err(Trouble::Here(format!("There isn't enough free space in {}.", folder.display()), there));
        }
        Ok(folder)
    }

    /// Removes old pictures. Only ones that were received are in that folder.
    fn tidy_pictures(&self) {
        for entry in self.options.pictures.read_dir().into_iter().flatten().flatten() {
            let changed = entry.metadata().and_then(|about| about.modified()).ok();
            if changed.and_then(|at| at.elapsed().ok()).is_some_and(|age| age > KEEP_PICTURES) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Connects to a paired device, wherever it is now.
    fn reach(&self, item: &Item, to_take: &str, stop: &Stop) -> Result<Connection, Trouble> {
        let c = self.connect(&item.device, &item.name, stop)?;
        if !c.peer.can(to_take) {
            return Err(Error::Rejected(format!("{} can't receive {to_take}.", item.name)).into());
        }
        Ok(c)
    }

    fn connect(&self, id: &str, name: &str, stop: &Stop) -> Result<Connection, Error> {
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
        self.store.met(&c.peer, &c.address().map(|a| a.to_string()).unwrap_or_default());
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
        if items.len() > MAX_ITEMS
            && let Some(oldest) = items.iter().position(|i| i.status.is_final())
        {
            items.remove(oldest);
        }
        (self.on_event)(Event::Item { item });
    }

    fn send_items(&self) {
        let items = self.items.lock().unwrap();
        (self.on_event)(Event::Items { items: items.iter().cloned().collect() });
    }

    /// Changes an item that hasn't ended yet.
    fn change(&self, id: &str, edit: impl FnOnce(&mut Item)) {
        let mut items = self.items.lock().unwrap();
        let Some(item) = items.iter_mut().find(|i| i.id == id && !i.status.is_final()) else { return };
        edit(item);
        (self.on_event)(Event::Item { item: item.clone() });
    }

    /// Says how something ended. What the user cancelled stays cancelled, unless it was already done by then.
    fn settle(&self, id: &str, status: Status, first_saved: Option<PathBuf>) {
        let mut items = self.items.lock().unwrap();
        let Some(item) = items.iter_mut().find(|i| i.id == id) else { return };
        if item.status.is_final() && status != Status::Done {
            return;
        }
        if let Content::Files { size, done, saved, .. } = &mut item.content
            && status == Status::Done
        {
            (*done, *saved) = (*size, first_saved);
        }
        item.status = status;
        (self.on_event)(Event::Item { item: item.clone() });
    }

    fn edit(&self, edit: impl FnOnce(&mut View)) {
        edit(&mut self.view.lock().unwrap());
        self.send_state();
    }

    /// The ones on the network, and then the other paired ones. Not those that only show casts.
    fn devices(&self) -> Vec<DeviceState> {
        let mut all: BTreeMap<_, _> = self.store.get(|s| {
            let state = |(id, d): (&String, &crate::store::Device)| {
                let (name, address) = (d.name.clone(), d.address.clone());
                (id.clone(), DeviceState { id: id.clone(), name, address, here: false, paired: true, always_accept: d.always_accept, camera: d.can.iter().any(|c| c == CAMERA) })
            };
            s.devices.iter().filter(|(_, d)| exchanges(&d.can)).map(state).collect()
        });
        for (f, _) in self.seen.lock().unwrap().values().filter(|(f, _)| exchanges(&f.can)) {
            let Found { id, name, address, can } = f.clone();
            let camera = can.iter().any(|c| c == CAMERA);
            let known = all.get(&id);
            let (paired, always_accept) = (known.is_some(), known.is_some_and(|d| d.always_accept));
            all.insert(id.clone(), DeviceState { id, name, address, here: true, paired, always_accept, camera });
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
            folder: self.folder().0,
        };
        (self.on_event)(Event::State { state });
    }
}

/// Whether a device takes text or files. One that said nothing yet may.
fn exchanges(can: &[String]) -> bool {
    can.is_empty() || can.iter().any(|can| can == TEXT || can == FILES)
}

/// Holds the place of the device that is pairing.
struct Slot(Arc<Shared>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.edit(|v| v.pairing = None);
    }
}

/// What the user sees of it.
fn describe_offer(offer: &Offer) -> Content {
    let (mut names, mut known) = (Vec::new(), HashSet::new());
    for path in offer.folders.iter().chain(offer.files.iter().map(|f| &f.path)) {
        let top = path.split('/').next().unwrap_or_default();
        if known.insert(top) && names.len() < MAX_NAMES {
            names.push(clean_name(top));
        }
    }
    Content::Files { names, chosen: known.len(), files: offer.files.len(), size: offer.size(), done: 0, saved: None, picture: offer.picture }
}

fn why_not(why: Trouble, name: &str) -> Status {
    let reason = match why {
        Trouble::Here(reason, _) | Trouble::Connection(Error::Rejected(reason)) => reason,
        // It comes from elsewhere.
        Trouble::There(reason) => shorten(&reason.replace(char::is_control, " "), 500).into(),
        Trouble::Connection(Error::Broken(text)) => {
            eprintln!("link: a transfer ended: {text}");
            format!("The connection to {name} was lost.")
        }
    };
    Status::Failed { reason }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or_default()
}
