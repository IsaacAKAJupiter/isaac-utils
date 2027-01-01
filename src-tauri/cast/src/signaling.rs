//! Meets receivers and exchanges messages with them, encrypted once they're paired. The sender's side of the companion
//! app's Signaling.kt and Security.kt.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::os::windows::io::AsRawSocket;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::Generate;
use p256::pkcs8::{DecodePublicKey, EncodePublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windows::Win32::Networking::WinSock::{POLLRDNORM, SOCKET, WSAPOLLFD, WSAPoll};

use crate::quality::Quality;
use crate::stop::Stop;

const PROTOCOL_VERSION: u32 = 2;
const DEFAULT_PORT: u16 = 27800;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_MESSAGE: usize = 256 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Message {
    Hello(Hello),
    Reject {
        reason: String,
    },
    Pairing,
    Proof {
        value: String,
    },
    WrongPin,
    Offer {
        sdp: String,
    },
    Answer {
        sdp: String,
    },
    Candidate {
        mid: Option<String>,
        index: u32,
        candidate: String,
    },
    Playback {
        fps: u32,
    },
    Pause {
        on: bool,
    },
    Bye,
    /// From a newer version.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hello {
    pub protocol: u32,
    pub name: String,
    pub supported: Vec<Quality>,
    pub id: String,
    pub key: String,
    pub known: bool,
    pub resuming: bool,
}

#[derive(Clone, Debug)]
pub enum Error {
    /// The receiver says no. The text is meant for the user.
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

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Broken(e.to_string())
    }
}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Error::Broken(e.to_string())
    }
}

type Result<T> = std::result::Result<T, Error>;

fn broken<T>(text: &str) -> Result<T> {
    Err(Error::Broken(text.into()))
}

struct LineCipher {
    aead: Aes256Gcm,
    count: u64,
}

impl LineCipher {
    fn new(key: [u8; 32]) -> Self {
        LineCipher { aead: Aes256Gcm::new(&key.into()), count: 0 }
    }

    fn nonce(&mut self) -> Nonce<aes_gcm::aead::consts::U12> {
        let mut nonce = [0; 12];
        nonce[..8].copy_from_slice(&self.count.to_le_bytes());
        self.count += 1;
        nonce.into()
    }

    fn seal(&mut self, text: &[u8]) -> String {
        let nonce = self.nonce();
        hex::encode(self.aead.encrypt(&nonce, text).expect("messages are far below the limit"))
    }

    fn open(&mut self, line: &str) -> Option<Vec<u8>> {
        let nonce = self.nonce();
        self.aead.decrypt(&nonce, hex::decode(line).ok()?.as_slice()).ok()
    }
}

fn mac(key: &[u8], parts: &[&[u8]]) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("any length works");
    parts.iter().for_each(|part| mac.update(part));
    mac
}

/// Sends messages, from any thread.
#[derive(Clone)]
pub struct Outgoing {
    line: Arc<Mutex<(TcpStream, Option<LineCipher>)>>,
    closed: Arc<AtomicBool>,
}

impl Outgoing {
    pub fn send(&self, message: &Message) -> Result<()> {
        self.send_line(&serde_json::to_string(message).expect("always valid"))
    }

    fn send_line(&self, text: &str) -> Result<()> {
        let mut guard = self.line.lock().unwrap();
        let (stream, cipher) = &mut *guard;
        let mut line = match cipher {
            Some(cipher) => cipher.seal(text.as_bytes()),
            None => text.to_owned(),
        };
        line.push('\n');
        Ok(stream.write_all(line.as_bytes())?)
    }

    /// Also unblocks a thread that is receiving.
    pub fn close(&self) {
        self.closed.store(true, Relaxed);
        let _ = self.line.lock().unwrap().0.shutdown(Shutdown::Both);
    }
}

pub struct Signaling {
    reader: Lines,
    decrypt: Option<LineCipher>,
    pub out: Outgoing,
    secret: [u8; 32],
    pub peer: Hello,
    /// The receiver knows this PC. Without that, its key is no use.
    pub is_known: bool,
}

impl Signaling {
    pub fn connect(address: &str, name: &str, own_id: &str, resuming: bool, stop: &Stop) -> Result<Self> {
        let address = if address.contains(':') { address.into() } else { format!("{address}:{DEFAULT_PORT}") };
        let address = address.to_socket_addrs()?.next().ok_or(Error::Broken("no such address".into()))?;
        let stream = open(address, stop)?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(ANSWER_TIMEOUT))?;
        let closed = Arc::new(AtomicBool::new(false));
        let out = Outgoing { line: Arc::new(Mutex::new((stream.try_clone()?, None))), closed: closed.clone() };
        stop.closes(Some(out.clone()));
        let mut reader = Lines { reader: BufReader::new(stream), closed };

        let private = EphemeralSecret::generate();
        let public = private.public_key().to_public_key_der().expect("always valid");
        let mine = serde_json::to_string(&Message::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            name: name.into(),
            id: own_id.into(),
            key: hex::encode(public.as_bytes()),
            resuming,
            ..Default::default()
        }))
        .expect("always valid");
        out.send_line(&mine)?;
        let line = reader.next(Some(ANSWER_TIMEOUT))?;
        let peer = match serde_json::from_str(&line) {
            Ok(Message::Hello(peer)) => peer,
            Ok(Message::Reject { reason }) => return Err(Error::Rejected(reason)),
            _ => return broken("that address isn't a screencast receiver"),
        };
        if peer.protocol != PROTOCOL_VERSION {
            return Err(Error::Rejected("The two devices have different app versions. Update both.".into()));
        }
        let Some(key) = hex::decode(&peer.key).ok().and_then(|der| p256::PublicKey::from_public_key_der(&der).ok())
        else {
            return broken("the other device sent an unusable key");
        };
        let shared = private.diffie_hellman(&key);
        let transcript = Sha256::digest(format!("{mine}\n{line}"));
        let secret = mac(shared.raw_secret_bytes(), &[&transcript]).finalize().into_bytes().into();
        let is_known = peer.known;
        Ok(Signaling { reader, decrypt: None, out, secret, peer, is_known })
    }

    fn derive(&self, purpose: &str, input: &[u8]) -> Hmac<Sha256> {
        mac(&self.secret, &[purpose.as_bytes(), &[0], input])
    }

    fn derive_key(&self, purpose: &str, input: &[u8]) -> [u8; 32] {
        self.derive(purpose, input).finalize().into_bytes().into()
    }

    /// Blocks for the next message. Until encryption starts, only for a few seconds.
    pub fn receive(&mut self) -> Result<Message> {
        let line = self.reader.next(self.decrypt.is_none().then_some(ANSWER_TIMEOUT))?;
        let text = match &mut self.decrypt {
            None => line.into_bytes(),
            Some(cipher) => match cipher.open(&line) {
                Some(text) => text,
                None => return broken("a message was damaged or changed on the way"),
            },
        };
        serde_json::from_slice(&text).map_err(|e| Error::Broken(e.to_string()))
    }

    /// Shows the receiver that this PC is already paired, and checks that it's the same receiver.
    pub fn prove(&mut self, key: &[u8]) -> Result<()> {
        if !self.exchange_proofs(key)? {
            return broken("pairing was interrupted");
        }
        self.encrypt(key)
    }

    /// Asks the receiver to show a PIN.
    pub fn request_pairing(&mut self) -> Result<()> {
        self.out.send(&Message::Pairing)?;
        match self.receive()? {
            Message::Pairing => Ok(()),
            Message::Reject { reason } => Err(Error::Rejected(reason)),
            _ => broken("pairing was interrupted"),
        }
    }

    /// Returns the key to prove it with next time, or nothing if the PIN was wrong and the user may try again.
    pub fn try_pin(&mut self, pin: &str) -> Result<Option<[u8; 32]>> {
        if !self.exchange_proofs(pin.as_bytes())? {
            return Ok(None);
        }
        let key = self.derive_key("pairing", &[]);
        self.encrypt(&key)?;
        Ok(Some(key))
    }

    fn exchange_proofs(&mut self, shared: &[u8]) -> Result<bool> {
        self.out.send(&Message::Proof { value: hex::encode(self.derive_key("proof-sender", shared)) })?;
        match self.receive()? {
            Message::WrongPin => Ok(false),
            Message::Reject { reason } => Err(Error::Rejected(reason)),
            Message::Proof { value } => {
                let proof = hex::decode(value).unwrap_or_default();
                match self.derive("proof-receiver", shared).verify_slice(&proof) {
                    Ok(()) => Ok(true),
                    Err(_) => Err(Error::Rejected(format!(
                        "{} couldn't show that it's the device you paired with.",
                        self.peer.name
                    ))),
                }
            }
            _ => broken("pairing was interrupted"),
        }
    }

    fn encrypt(&mut self, key: &[u8]) -> Result<()> {
        self.out.line.lock().unwrap().1 = Some(LineCipher::new(self.derive_key("cipher-sender", key)));
        self.decrypt = Some(LineCipher::new(self.derive_key("cipher-receiver", key)));
        Ok(())
    }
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

/// Reads what the receiver sends, without waiting for it once closed. Closing a connection doesn't make Windows end a
/// wait for it in another thread.
struct Lines {
    reader: BufReader<TcpStream>,
    closed: Arc<AtomicBool>,
}

impl Lines {
    /// Blocks for the next line, but for no longer than `timeout` if there is one.
    fn next(&mut self, timeout: Option<Duration>) -> Result<String> {
        let since = Instant::now();
        let mut line = Vec::new();
        loop {
            while self.reader.buffer().is_empty() && !has_news(self.reader.get_ref())? {
                if self.closed.load(Relaxed) {
                    return broken("the connection was closed");
                }
                if timeout.is_some_and(|t| since.elapsed() > t) {
                    return broken("the receiver didn't answer in time");
                }
            }
            let got = self.reader.fill_buf()?;
            let end = got.iter().position(|&b| b == b'\n');
            line.extend_from_slice(&got[..end.unwrap_or(got.len())]);
            let length = end.map_or(got.len(), |end| end + 1);
            self.reader.consume(length);
            if end.is_some() {
                return String::from_utf8(line).map_err(|e| Error::Broken(e.to_string()));
            }
            if length == 0 {
                return broken("the connection ended");
            }
            if line.len() > MAX_MESSAGE {
                return broken("message too large");
            }
        }
    }
}

/// Waits a moment until there's something to read, or the other side closed the connection.
fn has_news(stream: &TcpStream) -> Result<bool> {
    let fd = SOCKET(stream.as_raw_socket() as usize);
    let mut wanted = WSAPOLLFD { fd, events: POLLRDNORM, ..Default::default() };
    match unsafe { WSAPoll(&mut wanted, 1, 100) } {
        ..0 => Err(io::Error::last_os_error().into()),
        count => Ok(count > 0),
    }
}
