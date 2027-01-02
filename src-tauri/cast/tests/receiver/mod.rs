//! A stand-in for the phone, which does what the companion app does when someone casts to it.

use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::mpsc::{Receiver as Inbox, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use link::{CAST, Connection, Hello, Stop};
use serde_json::{Value, json};
use str0m::change::SdpOffer;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};

pub const ID: &str = "7e57";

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
    heard: Inbox<Heard>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    /// What it shares with the sender it's paired with.
    key: Mutex<Option<Vec<u8>>>,
    /// The one it shows.
    pin: Mutex<String>,
    /// Takes what to send, and nothing to hang up.
    line: Mutex<Option<Sender<Option<Value>>>>,
}

impl Receiver {
    pub fn start() -> Receiver {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (to, heard) = channel();
        let shared = Arc::new(Shared::default());
        let its = shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                // It ends whenever the sender hangs up.
                let _ = serve(stream.unwrap(), &its, &to);
            }
        });
        Receiver { address, heard, shared }
    }

    pub fn pin(&self) -> String {
        self.shared.pin.lock().unwrap().clone()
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
        let _ = self.shared.line.lock().unwrap().as_ref().unwrap().send(None);
    }

    pub fn forget_pairing(&self) {
        *self.shared.key.lock().unwrap() = None;
    }

    fn send(&self, message: Value) {
        self.shared.say(message);
    }
}

impl Shared {
    fn say(&self, message: Value) {
        let _ = self.line.lock().unwrap().as_ref().unwrap().send(Some(message));
    }
}

fn serve(stream: TcpStream, shared: &Arc<Shared>, heard: &Sender<Heard>) -> Result<(), link::Error> {
    let me = Hello { id: ID.into(), name: "Test TV".into(), can: vec![CAST.into()], ..Default::default() };
    let mut c = Connection::answer(stream, me, &Stop::default())?;
    let key = shared.key.lock().unwrap().clone();
    let new = c.authenticate(key, |pin| {
        *shared.pin.lock().unwrap() = pin.into();
        Ok(())
    })?;
    if let Some(key) = new {
        *shared.key.lock().unwrap() = Some(key.into());
    }
    let soon = Duration::from_secs(5);
    let asked: Value = c.receive_as(soon)?;
    assert_eq!(asked["type"], "cast");
    c.send(&json!({ "type": "cast", "supported": [{ "longSide": 1920, "fps": 60 }] }))?;
    let _ = heard.send(Heard::LetIn { resuming: asked["resuming"] == true });

    let (line, to_say) = channel();
    *shared.line.lock().unwrap() = Some(line);
    let (to, offers) = channel();
    let (its, tell) = (shared.clone(), heard.clone());
    std::thread::spawn(move || watch(offers, &its, &tell));
    loop {
        for message in to_say.try_iter() {
            let Some(message) = message else { return Ok(()) };
            c.send(&message)?;
        }
        if !c.has_news(Duration::from_millis(10))? {
            continue;
        }
        let message: Value = c.receive_as(soon)?;
        match message["type"].as_str().unwrap() {
            "offer" => to.send(message["sdp"].as_str().unwrap().to_owned()).unwrap(),
            "pause" => drop(heard.send(Heard::Pause(message["on"] == true))),
            "bye" => {
                let _ = heard.send(Heard::Bye);
                return Ok(());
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
    shared.say(answer);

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
