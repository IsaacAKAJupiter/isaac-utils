//! A stand-in for the phone, which does what the companion app does when someone casts to it.

use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream, UdpSocket};
use std::sync::mpsc::{Receiver as Inbox, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::Generate;
use p256::pkcs8::{DecodePublicKey, EncodePublicKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use str0m::change::SdpOffer;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};

#[derive(Debug, PartialEq)]
pub enum Heard {
    LetIn { resuming: bool },
    Picture,
    Sound,
    Pause(bool),
    Bye,
}

pub struct Receiver {
    pub address: String,
    pub pin: &'static str,
    heard: Inbox<Heard>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    /// What it shares with the sender it's paired with.
    key: Mutex<Option<[u8; 32]>>,
    line: Mutex<Option<Line>>,
}

impl Receiver {
    pub fn start() -> Receiver {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (to, heard) = channel();
        let shared = Arc::new(Shared::default());
        let (its, pin) = (shared.clone(), "123456");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                // It ends whenever the sender hangs up.
                let _ = serve(stream.unwrap(), &its, pin, &to);
            }
        });
        Receiver { address, pin, heard, shared }
    }

    pub fn wait(&self, what: &str, right: impl Fn(&Heard) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            match self.heard.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(heard) if right(&heard) => return,
                Ok(_) => {}
                Err(_) => panic!("the receiver never got {what}"),
            }
        }
    }

    pub fn forget(&self) {
        self.heard.try_iter().for_each(drop);
    }

    pub fn heard_any(&self, right: impl Fn(&Heard) -> bool) -> bool {
        self.heard.try_iter().any(|h| right(&h))
    }

    pub fn pause(&self, on: bool) {
        self.send(json!({ "type": "pause", "on": on }));
    }

    pub fn say_bye(&self) {
        self.send(json!({ "type": "bye" }));
    }

    pub fn hang_up(&self) {
        let _ = self.shared.line.lock().unwrap().as_ref().unwrap().stream.shutdown(Shutdown::Both);
    }

    pub fn forget_pairing(&self) {
        *self.shared.key.lock().unwrap() = None;
    }

    fn send(&self, message: Value) {
        self.shared.line.lock().unwrap().as_mut().unwrap().send(&message);
    }
}

struct Cipher(Aes256Gcm, u64);

impl Cipher {
    fn nonce(&mut self) -> Nonce<aes_gcm::aead::consts::U12> {
        let mut nonce = [0; 12];
        nonce[..8].copy_from_slice(&self.1.to_le_bytes());
        self.1 += 1;
        nonce.into()
    }
}

struct Line {
    stream: TcpStream,
    cipher: Option<Cipher>,
}

impl Line {
    fn send(&mut self, message: &Value) -> String {
        let text = message.to_string();
        let line = match &mut self.cipher {
            Some(cipher) => {
                let nonce = cipher.nonce();
                hex::encode(cipher.0.encrypt(&nonce, text.as_bytes()).unwrap())
            }
            None => text.clone(),
        };
        let _ = self.stream.write_all(format!("{line}\n").as_bytes());
        text
    }
}

fn mac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).unwrap();
    parts.iter().for_each(|part| mac.update(part));
    mac.finalize().into_bytes().into()
}

fn read(reader: &mut BufReader<TcpStream>, cipher: &mut Option<Cipher>) -> Option<(Value, String)> {
    let mut line = String::new();
    reader.read_line(&mut line).ok().filter(|&n| n > 0)?;
    let line = line.trim_end().to_owned();
    let text = match cipher {
        Some(cipher) => {
            let nonce = cipher.nonce();
            String::from_utf8(cipher.0.decrypt(&nonce, hex::decode(&line).unwrap().as_slice()).unwrap()).unwrap()
        }
        None => line.clone(),
    };
    Some((serde_json::from_str(&text).unwrap(), line))
}

/// Returns nothing once the connection ends.
fn serve(stream: TcpStream, shared: &Arc<Shared>, pin: &str, heard: &Sender<Heard>) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = Line { stream, cipher: None };
    let (hello, theirs) = read(&mut reader, &mut None)?;
    let private = EphemeralSecret::generate();
    let public = private.public_key().to_public_key_der().unwrap();
    let paired = *shared.key.lock().unwrap();
    let mine = line.send(&json!({
        "type": "hello", "protocol": 2, "name": "Test TV", "id": "test-tv", "known": paired.is_some(),
        "key": hex::encode(public.as_bytes()), "supported": [{ "longSide": 1920, "fps": 60 }],
    }));
    let key = p256::PublicKey::from_public_key_der(&hex::decode(hello["key"].as_str()?).unwrap()).unwrap();
    let transcript = Sha256::digest(format!("{theirs}\n{mine}"));
    let secret = mac(private.diffie_hellman(&key).raw_secret_bytes(), &[&transcript]);
    let derive = |purpose: &str, input: &[u8]| mac(&secret, &[purpose.as_bytes(), &[0], input]);

    let (mut expected, mut pairing) = (paired.map(|key| key.to_vec()), false);
    let key = loop {
        let (message, _) = read(&mut reader, &mut None)?;
        match message["type"].as_str()? {
            "pairing" => {
                (expected, pairing) = (Some(pin.as_bytes().to_vec()), true);
                line.send(&json!({ "type": "pairing" }));
            }
            "proof" => {
                let shared = expected.as_ref()?;
                if message["value"] != hex::encode(derive("proof-sender", shared)) {
                    line.send(&json!({ "type": "wrong-pin" }));
                    continue;
                }
                line.send(&json!({ "type": "proof", "value": hex::encode(derive("proof-receiver", shared)) }));
                break if pairing { derive("pairing", &[]) } else { paired? };
            }
            other => panic!("unexpected {other}"),
        }
    };
    *shared.key.lock().unwrap() = Some(key);
    let cipher = |purpose| Some(Cipher(Aes256Gcm::new(&derive(purpose, &key).into()), 0));
    line.cipher = cipher("cipher-receiver");
    let mut decrypt = cipher("cipher-sender");
    let _ = heard.send(Heard::LetIn { resuming: hello["resuming"] == true });
    *shared.line.lock().unwrap() = Some(line);

    let (to, offers) = channel();
    let (its, tell) = (shared.clone(), heard.clone());
    std::thread::spawn(move || watch(offers, &its, &tell));
    loop {
        let (message, _) = read(&mut reader, &mut decrypt)?;
        match message["type"].as_str()? {
            "offer" => to.send(message["sdp"].as_str()?.to_owned()).unwrap(),
            "pause" => drop(heard.send(Heard::Pause(message["on"] == true))),
            "bye" => {
                let _ = heard.send(Heard::Bye);
                return None;
            }
            _ => {}
        }
    }
}

/// Receives the picture and sound until the connection that the offer came over ends.
fn watch(offers: Inbox<String>, shared: &Shared, heard: &Sender<Heard>) {
    let Ok(offer) = offers.recv() else { return };
    let own = if_addrs::get_if_addrs().unwrap().into_iter().map(|i| i.ip());
    let own = own.filter(|ip| !ip.is_loopback() && matches!(ip, IpAddr::V4(_))).collect::<Vec<_>>();
    let socket = own.iter().find_map(|ip| UdpSocket::bind((*ip, 0)).ok()).expect("no network");
    let address = socket.local_addr().unwrap();
    socket.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
    let mut rtc = Rtc::new(Instant::now());
    rtc.add_local_candidate(Candidate::host(address, "udp").unwrap());
    let answer = rtc.sdp_api().accept_offer(SdpOffer::from_sdp_string(&offer).unwrap()).unwrap();
    let answer = json!({ "type": "answer", "sdp": answer.to_sdp_string() });
    shared.line.lock().unwrap().as_mut().unwrap().send(&answer);

    let mut picture = None;
    let mut buffer = [0; 2000];
    while rtc.is_alive() && !matches!(offers.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)) {
        loop {
            match rtc.poll_output().unwrap() {
                Output::Timeout(_) => break,
                Output::Transmit(packet) => drop(socket.send_to(&packet.contents, packet.destination)),
                Output::Event(Event::MediaAdded(m)) if m.kind.is_video() => picture = Some(m.mid),
                Output::Event(Event::MediaData(d)) => {
                    let _ = heard.send(if Some(d.mid) == picture { Heard::Picture } else { Heard::Sound });
                }
                Output::Event(_) => {}
            }
        }
        if let Ok((length, source)) = socket.recv_from(&mut buffer)
            && let Ok(contents) = buffer[..length].try_into()
        {
            let input = Receive { proto: Protocol::Udp, source, destination: address, contents };
            rtc.handle_input(Input::Receive(Instant::now(), input)).unwrap();
        }
        rtc.handle_input(Input::Timeout(Instant::now())).unwrap();
    }
}
