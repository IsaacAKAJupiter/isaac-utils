//! A connection to another device.
//!
//! Everything is sent in frames: four bytes with the length, and then that many bytes. Both sides first say hello. Then
//! they prove that they're paired, or pair. Everything after that is encrypted.
//!
//! An encrypted frame starts with a byte for its kind: a message in JSON, or a piece of a file.

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::pairing::{FrameCipher, KeyExchange, PIN_BITS, Secret, Side, new_pin, random};
use crate::stop::Stop;
use crate::store::Store;
use crate::system::has_news;

pub const DEFAULT_PORT: u16 = 27800;

const PROTOCOL: u32 = 3;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
const PIN_TIMEOUT: Duration = Duration::from_secs(120);
const PIN_TRIES: u32 = 3;

/// How often to look whether something was stopped.
const NEWS_WAIT: Duration = Duration::from_millis(100);

/// Before the other side has proved who it is, and after.
const MAX_FIRST_FRAME: usize = 16 * 1024;
const MAX_FRAME: usize = 8 * 1024 * 1024;

const MESSAGE: u8 = 0;
const DATA: u8 = 1;

/// What encrypting adds, and the byte for the kind.
const FRAME_EXTRA: usize = 17;

/// What paired devices send each other.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Message {
    Text {
        id: String,
        text: String,
    },
    /// Files that the sender wants to send. They follow in this order, as data, once the other side accepts them.
    Files {
        id: String,
        files: Vec<Listed>,
        #[serde(default)]
        folders: Vec<String>,
        /// It's one picture, which was just taken for this.
        #[serde(default)]
        picture: bool,
    },
    Accepted {
        id: String,
        /// So many files are there already, from before the connection broke, and so many bytes of the next one.
        #[serde(default)]
        complete: usize,
        #[serde(default)]
        partial: u64,
    },
    /// Asks the user of a phone to take a picture for this computer. `Received` means that they see the question.
    AskPicture {
        id: String,
    },
    /// All data of a file has been sent.
    FileEnd {
        /// SHA-256, in hex.
        hash: String,
    },
    /// The item with that ID arrived.
    Received {
        id: String,
    },
    /// Either side gave up, or didn't want it. The text is meant for the user.
    Ended {
        id: String,
        reason: String,
    },
    /// Said now and then while there is nothing else to say.
    StillHere,
    /// From a newer version.
    #[serde(other)]
    Unknown,
}

/// A file that is going to be sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Listed {
    /// Starts with the name of the file or folder that the user chose. Always with slashes.
    pub path: String,
    pub size: u64,
    /// Milliseconds since 1970, or 0.
    #[serde(default)]
    pub modified: u64,
}

pub enum News {
    Message(Message),
    Data(Vec<u8>),
}

/// What devices say before the connection is encrypted.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum Step {
    Hello(Hello),
    Proof {
        value: String,
    },
    /// The answerer doesn't know the caller, or has another key for it.
    NotPaired,
    /// From the caller: show a PIN. From the answerer: it's on the screen.
    Pairing,
    Commit {
        value: String,
    },
    Reveal {
        value: String,
    },
    /// The answerer shows a new one.
    WrongPin,
    /// The text is meant for the user.
    Reject {
        reason: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hello {
    pub protocol: u32,
    pub id: String,
    pub name: String,
    /// Where this device answers others, or 0.
    pub port: u16,
    /// What it can do, such as `TEXT`.
    pub can: Vec<String>,
    /// New for every connection, and filled in by it.
    pub key: String,
}

impl Hello {
    /// How a computer introduces itself.
    pub fn of_computer(store: &Store, name: &str, port: u16) -> Hello {
        let id = store.get(|s| s.id.clone());
        Hello { id, name: clean_name(name), port, can: crate::computer_can(), ..Default::default() }
    }

    pub fn can(&self, what: &str) -> bool {
        self.can.iter().any(|can| can == what)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// It makes no sense to try again. The text is meant for the user.
    Rejected(String),
    /// The connection or the other side broke.
    Broken(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (Error::Rejected(text) | Error::Broken(text)) = self;
        f.write_str(text)
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Broken(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn broken<T>(text: &str) -> Result<T> {
    Err(Error::Broken(text.into()))
}

pub struct Connection {
    stream: TcpStream,
    stop: Stop,
    side: Side,
    secret: Secret,
    ciphers: Option<(FrameCipher, FrameCipher)>,
    pub peer: Hello,
}

impl Connection {
    /// Connects to a device. `me` says who is calling.
    pub fn call(address: &str, me: Hello, stop: &Stop) -> Result<Connection> {
        let address = if address.contains(':') { address.into() } else { format!("{address}:{DEFAULT_PORT}") };
        let address = address.to_socket_addrs()?.next().ok_or(Error::Broken("no such address".into()))?;
        let stream = open(address, stop)?;
        Self::greet(stream, me, stop, Side::Caller)
    }

    /// Talks to a device that connected to this one.
    pub fn answer(stream: TcpStream, me: Hello, stop: &Stop) -> Result<Connection> {
        Self::greet(stream, me, stop, Side::Answerer)
    }

    fn greet(mut stream: TcpStream, me: Hello, stop: &Stop, side: Side) -> Result<Connection> {
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(ANSWER_TIMEOUT))?;
        let exchange = KeyExchange::new();
        let own_id = me.id.clone();
        let mine = Step::Hello(Hello { protocol: PROTOCOL, key: exchange.public_key(), ..me });
        let mine = serde_json::to_vec(&mine).expect("always valid");
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        let theirs = match side {
            Side::Caller => {
                write_frame(&mut stream, &mine)?;
                read_frame(&mut stream, MAX_FIRST_FRAME, Some(deadline), stop)?
            }
            Side::Answerer => {
                let theirs = read_frame(&mut stream, MAX_FIRST_FRAME, Some(deadline), stop)?;
                // Anything that isn't Isaac Utils, such as a website, gets no answer at all.
                if !matches!(parse(&theirs), Ok(Step::Hello(_))) {
                    return broken("something else connected");
                }
                write_frame(&mut stream, &mine)?;
                theirs
            }
        };
        let mut peer = match parse(&theirs)? {
            Step::Hello(peer) => peer,
            Step::Reject { reason } => return Err(Error::Rejected(reason)),
            _ => return broken("it didn't say hello"),
        };
        if peer.protocol != PROTOCOL {
            return Err(Error::Rejected("The two devices have different versions of Isaac Utils. Update both.".into()));
        }
        if peer.id == own_id {
            return Err(Error::Rejected("That is this device itself.".into()));
        }
        if peer.id.is_empty() || peer.id.len() > 64 || !peer.id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return broken("it has an unusable ID");
        }
        peer.name = clean_name(&peer.name);
        let said: [&[u8]; 2] = if side == Side::Caller { [&mine, &theirs] } else { [&theirs, &mine] };
        let Some(secret) = exchange.agree(&peer.key, &said) else { return broken("it sent an unusable key") };
        Ok(Connection { stream, stop: stop.clone(), side, secret, ciphers: None, peer })
    }

    // The caller's side of proving and pairing

    /// Shows that this device is paired, and checks that it's the same device as before. Returns false if the other side
    /// says they aren't paired.
    pub fn prove(&mut self, key: &[u8]) -> Result<bool> {
        self.say(&Step::Proof { value: self.secret.proof(Side::Caller, key) })?;
        match self.hear(ANSWER_TIMEOUT)? {
            Step::Proof { value } if self.secret.check_proof(Side::Answerer, key, &value) => {
                self.encrypt(key);
                Ok(true)
            }
            Step::Proof { .. } => Err(Error::Rejected(self.not_the_same())),
            Step::NotPaired => Ok(false),
            _ => broken("it didn't prove who it is"),
        }
    }

    fn not_the_same(&self) -> String {
        format!("{} couldn't show that it's the device you paired with.", self.peer.name)
    }

    /// Pairs, and returns the key to prove it with next time. `ask_pin` gets whether the last PIN was wrong, and something
    /// to call now and then while the user types, which fails once the other side gives up.
    pub fn pair(
        &mut self,
        mut ask_pin: impl FnMut(bool, &mut dyn FnMut() -> Result<()>) -> Result<u32>,
    ) -> Result<[u8; 32]> {
        self.say(&Step::Pairing)?;
        let mut wrong = false;
        loop {
            match self.hear(ANSWER_TIMEOUT)? {
                Step::Pairing => {}
                _ => return broken("pairing was interrupted"),
            }
            let pin = ask_pin(wrong, &mut || self.check_open())?;
            if self.compare_pin(pin)? {
                return Ok(self.finish_pairing());
            }
            wrong = true;
        }
    }

    /// Nothing should arrive while the user types, unless the other side gives up.
    fn check_open(&mut self) -> Result<()> {
        if !has_news(&self.stream, NEWS_WAIT)? {
            return Ok(());
        }
        self.hear(ANSWER_TIMEOUT)?;
        broken("pairing was interrupted")
    }

    /// Returns false if the other side says that the PIN is wrong.
    fn compare_pin(&mut self, pin: u32) -> Result<bool> {
        for bit in 0..PIN_BITS {
            let nonce = random();
            self.say(&Step::Commit { value: self.secret.commit(Side::Caller, pin, bit, &nonce) })?;
            let commit = match self.hear(ANSWER_TIMEOUT)? {
                Step::Commit { value } => value,
                _ => return broken("pairing was interrupted"),
            };
            self.say(&Step::Reveal { value: hex::encode(nonce) })?;
            match self.hear(ANSWER_TIMEOUT)? {
                Step::Reveal { value } if self.secret.check_commit(Side::Answerer, pin, bit, &commit, &value) => {}
                // It said that the PIN was right so far, so it doesn't know it itself.
                Step::Reveal { .. } => return Err(Error::Rejected(self.not_the_same_pin())),
                Step::WrongPin => return Ok(false),
                _ => return broken("pairing was interrupted"),
            }
        }
        Ok(true)
    }

    fn not_the_same_pin(&self) -> String {
        format!("{} didn't know its own PIN. Something may be interfering, so you aren't paired.", self.peer.name)
    }

    // The answerer's side

    /// Returns once the caller has shown that it's paired, with the key if it's a new one. `show_pin` gets each PIN to
    /// show. Returning an error from it turns the caller away.
    pub fn authenticate(
        &mut self,
        key: Option<Vec<u8>>,
        mut show_pin: impl FnMut(&str) -> Result<()>,
    ) -> Result<Option<[u8; 32]>> {
        let mut first = self.hear(ANSWER_TIMEOUT)?;
        if let Step::Proof { value } = &first {
            if let Some(key) = key.filter(|key| self.secret.check_proof(Side::Caller, key, value)) {
                self.say(&Step::Proof { value: self.secret.proof(Side::Answerer, &key) })?;
                self.encrypt(&key);
                return Ok(None);
            }
            self.say(&Step::NotPaired)?;
            first = self.hear(ANSWER_TIMEOUT)?;
        }
        if !matches!(first, Step::Pairing) {
            return broken("it didn't prove who it is");
        }
        for _ in 0..PIN_TRIES {
            // A new one each time, as a wrong try tells a little about the PIN.
            let pin = new_pin();
            if let Err(e) = show_pin(&format!("{pin:06}")) {
                self.reject(&e);
                return Err(e);
            }
            self.say(&Step::Pairing)?;
            match self.expect_pin(pin) {
                Ok(true) => return Ok(Some(self.finish_pairing())),
                Ok(false) => self.say(&Step::WrongPin)?,
                Err(e) => {
                    if self.stop.is_stopped() {
                        self.reject(&Error::Rejected("The other device cancelled the pairing.".into()));
                    }
                    return Err(e);
                }
            }
        }
        let e = Error::Rejected(format!("The PIN was wrong {PIN_TRIES} times. Pair again to get a new one."));
        self.reject(&e);
        Err(e)
    }

    fn expect_pin(&mut self, pin: u32) -> Result<bool> {
        for bit in 0..PIN_BITS {
            // The user has to type it first.
            let commit = match self.hear(if bit == 0 { PIN_TIMEOUT } else { ANSWER_TIMEOUT })? {
                Step::Commit { value } => value,
                _ => return broken("pairing was interrupted"),
            };
            let nonce = random();
            self.say(&Step::Commit { value: self.secret.commit(Side::Answerer, pin, bit, &nonce) })?;
            let Step::Reveal { value } = self.hear(ANSWER_TIMEOUT)? else { return broken("pairing was interrupted") };
            if !self.secret.check_commit(Side::Caller, pin, bit, &commit, &value) {
                return Ok(false);
            }
            self.say(&Step::Reveal { value: hex::encode(nonce) })?;
        }
        Ok(true)
    }

    /// Tells the other side why not, if it's for the user.
    fn reject(&mut self, why: &Error) {
        if let Error::Rejected(reason) = why {
            let _ = self.say(&Step::Reject { reason: reason.clone() });
        }
    }

    // Both

    fn finish_pairing(&mut self) -> [u8; 32] {
        let key = self.secret.new_pairing_key();
        self.encrypt(&key);
        key
    }

    fn encrypt(&mut self, key: &[u8]) {
        self.ciphers = Some((self.secret.cipher(self.side, key), self.secret.cipher(self.side.other(), key)));
    }

    fn say(&mut self, step: &Step) -> Result<()> {
        write_frame(&mut self.stream, &serde_json::to_vec(step).expect("always valid"))
    }

    fn hear(&mut self, timeout: Duration) -> Result<Step> {
        let deadline = Instant::now() + timeout;
        match parse(&read_frame(&mut self.stream, MAX_FIRST_FRAME, Some(deadline), &self.stop)?)? {
            Step::Reject { reason } => Err(Error::Rejected(reason)),
            step => Ok(step),
        }
    }

    /// Only works once paired. It's a `Message`, or one of a cast.
    pub fn send(&mut self, message: &impl Serialize) -> Result<()> {
        if self.send_if_it_fits(message)? { Ok(()) } else { broken("that is too big to send") }
    }

    /// Returns false, and sends nothing, if it's more than the other side takes at once.
    pub fn send_if_it_fits(&mut self, message: &impl Serialize) -> Result<bool> {
        let message = serde_json::to_vec(message).expect("always valid");
        if message.len() + FRAME_EXTRA > MAX_FRAME {
            return Ok(false);
        }
        self.send_frame(MESSAGE, &message).map(|()| true)
    }

    /// A piece of a file.
    pub fn send_data(&mut self, data: &[u8]) -> Result<()> {
        self.send_frame(DATA, data)
    }

    fn send_frame(&mut self, kind: u8, data: &[u8]) -> Result<()> {
        let Some((seal, _)) = &mut self.ciphers else { return broken("not paired yet") };
        let mut frame = Vec::with_capacity(data.len() + FRAME_EXTRA);
        frame.push(kind);
        frame.extend_from_slice(data);
        write_frame(&mut self.stream, &seal.seal(&frame))
    }

    /// Waits for the next message or piece of a file, but only so long. Skips what only newer versions know.
    pub fn next(&mut self, timeout: Duration) -> Result<News> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.next_frame(deadline)? {
                (MESSAGE, message) => match parse(&message)? {
                    Message::Unknown => {}
                    message => return Ok(News::Message(message)),
                },
                (DATA, data) => return Ok(News::Data(data)),
                _ => {}
            }
        }
    }

    /// Returns its kind and what's in it.
    fn next_frame(&mut self, deadline: Instant) -> Result<(u8, Vec<u8>)> {
        let Some((_, open)) = &mut self.ciphers else { return broken("not paired yet") };
        let frame = read_frame(&mut self.stream, MAX_FRAME, Some(deadline), &self.stop)?;
        let Some(mut frame) = open.open(&frame) else {
            return broken("something was damaged or changed on the way");
        };
        if frame.is_empty() {
            return broken("it sent nothing");
        }
        let kind = frame.remove(0);
        Ok((kind, frame))
    }

    /// Waits for the next message of a cast, which has its own kinds.
    pub fn receive_as<T: DeserializeOwned>(&mut self, timeout: Duration) -> Result<T> {
        let deadline = Instant::now() + timeout;
        loop {
            if let (MESSAGE, message) = self.next_frame(deadline)? {
                return parse(&message);
            }
        }
    }

    /// Waits for the next message, when no files are expected.
    pub fn receive(&mut self, timeout: Duration) -> Result<Message> {
        match self.next(timeout)? {
            News::Message(message) => Ok(message),
            News::Data(_) => broken("it sent a file that nobody asked for"),
        }
    }

    /// Whether there's something to receive, or the other side closed the connection. Waits for that only so long.
    pub fn has_news(&self, wait: Duration) -> Result<bool> {
        Ok(has_news(&self.stream, wait)?)
    }

    /// How long the other side may take to receive something.
    pub fn allow(&self, time: Duration) -> Result<()> {
        Ok(self.stream.set_write_timeout(Some(time))?)
    }

    /// Ends the connection so that the last message still arrives. Just closing it could throw that away, if the other
    /// side is still sending something. Waits only so long for the other side to hang up too.
    pub fn hang_up(&mut self, patience: Duration) {
        let _ = self.stream.shutdown(Shutdown::Write);
        let (since, mut ignored) = (Instant::now(), vec![0; 64 * 1024]);
        while since.elapsed() < patience {
            match has_news(&self.stream, NEWS_WAIT) {
                Ok(false) => {}
                Ok(true) if matches!(self.stream.read(&mut ignored), Ok(1..)) => {}
                _ => return,
            }
        }
    }

    pub fn address(&self) -> Option<SocketAddr> {
        self.stream.peer_addr().ok()
    }
}

fn parse<T: DeserializeOwned>(json: &[u8]) -> Result<T> {
    serde_json::from_slice(json).map_err(|e| Error::Broken(e.to_string()))
}

/// Names come from elsewhere, so nothing in them should surprise.
pub fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name = shorten(name.trim(), 63).trim_end();
    if name.is_empty() { "Unnamed device".into() } else { name.into() }
}

/// Cuts off what doesn't fit in so many bytes.
pub fn shorten(text: &str, bytes: usize) -> &str {
    let mut end = text.len().min(bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn write_frame(stream: &mut TcpStream, data: &[u8]) -> Result<()> {
    // In one go, so it isn't sent as two packets.
    let mut frame = Vec::with_capacity(4 + data.len());
    frame.extend_from_slice(&(data.len() as u32).to_le_bytes());
    frame.extend_from_slice(data);
    let (since, patience) = (Instant::now(), stream.write_timeout()?);
    let mut left = &frame[..];
    while !left.is_empty() {
        // The timeout starts again with every part that gets through.
        if patience.is_some_and(|patience| since.elapsed() >= patience) {
            return broken("it takes nothing any more");
        }
        match stream.write(left)? {
            0 => return broken("the connection ended"),
            sent => left = &left[sent..],
        }
    }
    Ok(())
}

fn read_frame(stream: &mut TcpStream, max: usize, deadline: Option<Instant>, stop: &Stop) -> Result<Vec<u8>> {
    let mut length = [0; 4];
    read_exact(stream, &mut length, deadline, stop)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > max {
        return broken("it sent something too big");
    }
    let mut data = vec![0; length];
    read_exact(stream, &mut data, deadline, stop)?;
    Ok(data)
}

fn read_exact(stream: &mut TcpStream, data: &mut [u8], deadline: Option<Instant>, stop: &Stop) -> Result<()> {
    let mut got = 0;
    while got < data.len() {
        if stop.is_stopped() {
            return broken("stopped");
        }
        if deadline.is_some_and(|deadline| Instant::now() > deadline) {
            return broken("it didn't answer in time");
        }
        if has_news(stream, NEWS_WAIT)? {
            match stream.read(&mut data[got..])? {
                0 => return broken("the connection ended"),
                more => got += more,
            }
        }
    }
    Ok(())
}

/// Connects, but doesn't wait for that once stopped.
fn open(address: SocketAddr, stop: &Stop) -> Result<TcpStream> {
    let (to, opened) = channel();
    std::thread::spawn(move || to.send(TcpStream::connect_timeout(&address, ANSWER_TIMEOUT)));
    loop {
        if let Ok(result) = opened.recv_timeout(Duration::from_millis(20)) {
            return Ok(result?);
        }
        if stop.is_stopped() {
            return broken("stopped");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread::spawn;

    fn me(id: &str) -> Hello {
        Hello { id: id.into(), name: format!("Device {id}"), ..Default::default() }
    }

    /// Runs both sides of a connection and returns what came of them.
    fn meet<A: Send + 'static, B>(
        caller: impl FnOnce(&mut Connection) -> A + Send + 'static,
        answerer: impl FnOnce(&mut Connection) -> B,
    ) -> (A, B) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let calling =
            spawn(move || caller(&mut Connection::call(&address, me("aa"), &Stop::default()).unwrap()));
        let stream = listener.accept().unwrap().0;
        let answer = answerer(&mut Connection::answer(stream, me("bb"), &Stop::default()).unwrap());
        (calling.join().unwrap(), answer)
    }

    const SOON: Duration = Duration::from_secs(5);

    #[test]
    fn pairs_and_then_talks() {
        let (shown, pins) = channel::<u32>();
        let (caller, answerer) = meet(
            move |c| {
                let mut tries = 0;
                let key = c.pair(|wrong, _| {
                    tries += 1;
                    assert_eq!(wrong, tries == 2);
                    let pin = pins.recv().unwrap();
                    // The first try has only the last bit wrong, which takes the longest to notice.
                    Ok(if tries == 1 { pin ^ 1 << (PIN_BITS - 1) } else { pin })
                });
                c.send(&Message::Text { id: "1".into(), text: "Zoë".into() }).unwrap();
                assert_eq!(c.receive(SOON), Ok(Message::Received { id: "1".into() }));
                key.unwrap()
            },
            move |c| {
                assert_eq!(c.peer.name, "Device aa");
                let key = c.authenticate(None, |pin| {
                    shown.send(pin.parse().unwrap()).unwrap();
                    Ok(())
                });
                assert_eq!(c.receive(SOON), Ok(Message::Text { id: "1".into(), text: "Zoë".into() }));
                c.send(&Message::Received { id: "1".into() }).unwrap();
                key.unwrap().unwrap()
            },
        );
        assert_eq!(caller, answerer);
    }

    #[test]
    fn gives_up_after_three_wrong_pins() {
        let (caller, answerer) = meet(
            |c| {
                let mut tries = 0;
                let result = c.pair(|_, _| {
                    tries += 1;
                    Ok(1_000_001)
                });
                (tries, result)
            },
            |c| {
                let mut pins = vec![];
                let result = c.authenticate(None, |pin| {
                    pins.push(pin.to_owned());
                    Ok(())
                });
                pins.dedup();
                (pins.len(), result)
            },
        );
        let wrong = Error::Rejected("The PIN was wrong 3 times. Pair again to get a new one.".into());
        assert_eq!(caller, (3, Err(wrong.clone())));
        assert_eq!(answerer, (3, Err(wrong)));
    }

    #[test]
    fn recognizes_paired_devices() {
        let proved = meet(|c| c.prove(&[1; 32]), |c| c.authenticate(Some(vec![1; 32]), |_| unreachable!()));
        assert_eq!(proved, (Ok(true), Ok(None)));

        // With another key, or none, they may pair again.
        for key in [Some(vec![2; 32]), None] {
            let refusal = || Error::Rejected("Not now.".into());
            let (caller, answerer) = meet(
                |c| (c.prove(&[1; 32]), c.pair(|_, _| unreachable!())),
                |c| c.authenticate(key, |_| Err(refusal())),
            );
            assert_eq!(caller, (Ok(false), Err(refusal())));
            assert_eq!(answerer, Err(refusal()));
        }
    }

    #[test]
    fn notices_an_impostor() {
        // It says that it has the key, or knows the PIN, but doesn't.
        let (caller, _) = meet(
            |c| c.prove(&[1; 32]),
            |c| {
                c.hear(SOON).unwrap();
                c.say(&Step::Proof { value: c.secret.proof(Side::Answerer, &[2; 32]) }).unwrap();
            },
        );
        assert!(matches!(caller, Err(Error::Rejected(_))));
        let (caller, _) = meet(
            |c| c.pair(|_, _| Ok(0b1)),
            |c| {
                c.hear(SOON).unwrap();
                c.say(&Step::Pairing).unwrap();
                c.hear(SOON).unwrap();
                let nonce = random();
                c.say(&Step::Commit { value: c.secret.commit(Side::Answerer, 0b0, 0, &nonce) }).unwrap();
                c.hear(SOON).unwrap();
                c.say(&Step::Reveal { value: hex::encode(nonce) }).unwrap();
                let _ = c.hear(SOON);
            },
        );
        assert!(matches!(caller, Err(Error::Rejected(_))));
    }

    #[test]
    fn says_nothing_before_it_is_paired() {
        let (caller, answerer) = meet(
            |c| c.send(&Message::Received { id: String::new() }),
            |c| (c.receive(SOON), c.authenticate(None, |_| unreachable!()).is_err()),
        );
        assert!(caller.is_err());
        assert_eq!(answerer, (broken("not paired yet"), true));
    }

    #[test]
    fn ignores_websites_and_itself() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let website = spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            stream.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            let mut answer = vec![];
            let _ = stream.read_to_end(&mut answer);
            answer
        });
        let stream = listener.accept().unwrap().0;
        assert!(Connection::answer(stream, me("bb"), &Stop::default()).is_err());
        assert_eq!(website.join().unwrap(), b"");

        let itself = spawn(move || Connection::call(&address.to_string(), me("bb"), &Stop::default()).err());
        let stream = listener.accept().unwrap().0;
        assert!(matches!(Connection::answer(stream, me("bb"), &Stop::default()), Err(Error::Rejected(_))));
        assert!(matches!(itself.join().unwrap(), Some(Error::Rejected(_))));
    }

    #[test]
    fn stops_waiting() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let stop = Stop::default();
        let its = stop.clone();
        let since = Instant::now();
        let calling = spawn(move || Connection::call(&address, me("aa"), &its).err());
        let _silent = listener.accept().unwrap();
        stop.stop();
        assert_eq!(calling.join().unwrap(), broken::<()>("stopped").err());
        assert!(since.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn cleans_names() {
        assert_eq!(clean_name(" Zoë's\n PC\u{7} "), "Zoë's PC");
        assert_eq!(clean_name("\n"), "Unnamed device");
        assert_eq!(clean_name(&"ë".repeat(50)), "ë".repeat(31));
    }

    #[test]
    fn skips_messages_from_newer_versions() {
        assert_eq!(parse::<Message>(br#"{"type":"picture","size":[1,2]}"#), Ok(Message::Unknown));
    }
}
