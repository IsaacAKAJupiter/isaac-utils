//! Two devices on one computer, which pair and send each other text and files. They only listen on this computer itself, so the
//! firewall doesn't ask anything.

use std::io::Read;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use link::{Command, Connection, Event, Hello, Link, Options, Stop};
use serde_json::{Value, json};

struct Device {
    link: Option<Link>,
    events: Receiver<Value>,
    state: Value,
    folder: PathBuf,
}

impl Device {
    fn new(name: &str) -> Device {
        let unique = format!("link-{name}-{}-{:?}", std::process::id(), std::thread::current().id());
        let folder = std::env::temp_dir().join(unique.replace(['(', ')'], ""));
        let mut device = Device { link: None, events: channel().1, state: Value::Null, folder };
        device.start(name);
        device
    }

    fn start(&mut self, name: &str) {
        self.link = None;
        let (to, events) = channel();
        let options = Options {
            settings: self.folder.join("devices.json"),
            downloads: self.folder.join("downloads"),
            pictures: self.folder.join("pictures"),
            name: Some(name.into()),
            listen: "127.0.0.1:0".parse().unwrap(),
            find: false,
        };
        let send = move |event: Event| drop(to.send(serde_json::to_value(event).unwrap()));
        (self.link, self.events) = (Some(Link::new(options, send).unwrap()), events);
        let since = Instant::now();
        while self.link.as_ref().unwrap().port() == 0 {
            assert!(since.elapsed() < Duration::from_secs(5), "it doesn't listen");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn address(&self) -> String {
        format!("127.0.0.1:{}", self.link.as_ref().unwrap().port())
    }

    fn tell(&self, command: Value) {
        self.link.as_ref().unwrap().obey(serde_json::from_value::<Command>(command).unwrap());
    }

    /// Waits for an event that `wanted` takes.
    fn wait<T>(&mut self, what: &str, mut wanted: impl FnMut(&Value) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let event = self.events.recv_timeout(left).unwrap_or_else(|_| panic!("no {what}, state {}", self.state));
            if event["event"] == "state" {
                self.state = event["state"].clone();
            }
            if let Some(result) = wanted(&event) {
                return result;
            }
        }
    }

    fn pin(&mut self) -> String {
        self.wait("PIN", |e| Some(e["state"]["pairing"]["pin"].as_str()?.into()))
    }

    fn asks_for_pin(&mut self, wrong: bool) {
        self.wait("question for a PIN", |e| {
            let pairing = &e["state"]["pairing"];
            (pairing["step"] == "typing" && pairing["wrong"] == wrong).then_some(())
        });
    }

    fn message(&mut self) -> String {
        self.wait("message", |e| {
            let text = e["state"]["message"].as_str().filter(|m| !m.is_empty())?;
            e["state"]["pairing"].is_null().then(|| text.into())
        })
    }

    fn pair_with(&mut self, other: &mut Device) -> String {
        self.tell(json!({"do": "pair", "id": "", "name": "typed", "address": other.address()}));
        let pin = other.pin();
        self.asks_for_pin(false);
        self.tell(json!({"do": "pin", "pin": pin}));
        self.wait("pairing", |e| (e["event"] == "paired").then(|| e["id"].as_str().unwrap().into()))
    }

    fn send(&mut self, to: &str, text: &str) -> Value {
        self.tell(json!({"do": "sendText", "to": to, "text": text}));
        self.wait("result", |e| (e["event"] == "item" && ended(&e["item"])).then(|| e["item"].clone()))
    }

    fn receive(&mut self) -> Value {
        self.wait("text", |e| (e["item"]["incoming"] == true).then(|| e["item"].clone()))
    }
}

/// Whether nothing more happens to it.
fn ended(item: &Value) -> bool {
    ["done", "failed", "cancelled"].iter().any(|s| item["status"] == *s)
}

impl Device {
    /// Makes a file to send, and returns where it is.
    fn file(&self, path: &str, data: &[u8]) -> String {
        let path = self.folder.join("own").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, data).unwrap();
        path.to_str().unwrap().into()
    }

    fn own(&self, path: &str) -> String {
        self.folder.join("own").join(path).to_str().unwrap().into()
    }

    fn send_files(&self, to: &str, paths: &[String]) {
        self.tell(json!({"do": "sendFiles", "to": to, "paths": paths}));
    }

    fn item(&mut self, status: &str) -> Value {
        self.wait(status, |e| (e["item"]["status"] == status).then(|| e["item"].clone()))
    }

    fn end(&mut self) -> Value {
        self.wait("end", |e| ended(&e["item"]).then(|| e["item"].clone()))
    }

    fn got(&self, path: &str) -> Vec<u8> {
        std::fs::read(self.folder.join("downloads").join(path)).unwrap()
    }

    /// The names of everything received.
    fn downloads(&self) -> Vec<String> {
        let Ok(all) = self.folder.join("downloads").read_dir() else { return Vec::new() };
        let mut all: Vec<_> = all.map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        all.sort();
        all
    }

    /// Something in between, which breaks the connection after so many bytes.
    fn breaks_after(&self, bytes: usize) -> String {
        let (real, listener) = (self.address(), TcpListener::bind("127.0.0.1:0").unwrap());
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let near = listener.accept().unwrap().0;
            let far = TcpStream::connect(real).unwrap();
            let (mut back_from, mut back_to) = (far.try_clone().unwrap(), near.try_clone().unwrap());
            std::thread::spawn(move || std::io::copy(&mut back_from, &mut back_to));
            let _ = std::io::copy(&mut (&near).take(bytes as u64), &mut &far);
            let _ = (near.shutdown(Shutdown::Both), far.shutdown(Shutdown::Both));
        });
        address
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.link = None;
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn pairs_once_and_sends_both_ways() {
    let (mut a, mut b) = (Device::new("Alpha"), Device::new("Beta"));
    let b_id = a.pair_with(&mut b);
    let sent = a.send(&b_id, "Hello, Zoë\n🎉");
    assert_eq!((&sent["status"], &sent["name"]), (&json!("done"), &json!("Beta")));
    let got = b.receive();
    assert_eq!((&got["text"], &got["name"]), (&json!("Hello, Zoë\n🎉"), &json!("Alpha")));

    // The one that showed the PIN knows where the other is, without ever finding it.
    let a_id = got["device"].as_str().unwrap().to_owned();
    assert_eq!(b.send(&a_id, "And back")["status"], "done");
    assert_eq!(a.receive()["text"], "And back");

    // Still paired after a restart. The port is another one then, so it says where it is by sending something.
    a.start("Alpha");
    b.start("Beta");
    a.tell(json!({"do": "sendText", "to": b_id, "text": "Whenever you are back"}));
    a.item("paused");
    a.tell(json!({"do": "pair", "id": b_id, "name": "Beta", "address": b.address()}));
    a.wait("recognition", |e| (e["event"] == "paired").then_some(()));
    assert_eq!(a.end()["status"], "done");
    assert_eq!(b.receive()["text"], "Whenever you are back");
    assert_eq!(a.send(&b_id, "x".repeat(900_000).as_str())["status"], "done");
    assert_eq!(b.receive()["text"].as_str().unwrap().len(), 900_000);
    assert_eq!(a.send(&b_id, "x".repeat(1_000_001).as_str())["status"], "failed");

    // Forgetting on one side is enough.
    b.tell(json!({"do": "forget", "id": a_id}));
    let refused = a.send(&b_id, "Hello?");
    assert_eq!(refused["reason"], "Beta isn't paired with this device any more. Pair them again.");
    assert_eq!(a.pair_with(&mut b), b_id);
    assert_eq!(a.send(&b_id, "Again")["status"], "done");
}

#[test]
fn a_wrong_pin_gets_a_new_one() {
    let (mut a, mut b) = (Device::new("Alpha"), Device::new("Beta"));
    a.tell(json!({"do": "pair", "id": "", "name": "typed", "address": b.address()}));
    let first = b.pin();
    a.asks_for_pin(false);
    let wrong = if first == "000000" { "000001" } else { "000000" };
    a.tell(json!({"do": "pin", "pin": wrong}));
    let second = b.wait("new PIN", |e| {
        let pin = e["state"]["pairing"]["pin"].as_str()?;
        (pin != first).then(|| pin.to_owned())
    });
    a.asks_for_pin(true);
    a.tell(json!({"do": "pin", "pin": second}));
    a.wait("pairing", |e| (e["event"] == "paired").then_some(()));
}

#[test]
fn either_side_can_cancel() {
    let (mut a, mut b) = (Device::new("Alpha"), Device::new("Beta"));
    let pair = |b: &Device| json!({"do": "pair", "id": "", "name": "typed", "address": b.address()});
    a.tell(pair(&b));
    b.pin();
    a.asks_for_pin(false);
    a.tell(json!({"do": "cancelPairing"}));
    b.wait("end of pairing", |e| (e["event"] == "state" && e["state"]["pairing"].is_null()).then_some(()));

    a.tell(pair(&b));
    b.pin();
    a.asks_for_pin(false);
    b.tell(json!({"do": "cancelPairing"}));
    assert_eq!(a.message(), "The other device cancelled the pairing.");
    // It isn't asked again right away.
    a.tell(pair(&b));
    assert_eq!(a.message(), "Beta doesn't accept new devices right now.");
}

#[test]
fn a_hidden_device_only_talks_to_paired_ones() {
    let (mut a, mut b) = (Device::new("Alpha"), Device::new("Beta"));
    let b_id = a.pair_with(&mut b);
    b.tell(json!({"do": "visible", "on": false}));
    assert_eq!(a.send(&b_id, "Still works")["status"], "done");
    let mut c = Device::new("Gamma");
    c.tell(json!({"do": "pair", "id": "", "name": "typed", "address": b.address()}));
    assert_eq!(c.message(), "Beta doesn't accept new devices right now.");
}

#[test]
fn files_ask_first_and_arrive_complete() {
    let (mut a, mut b) = (Device::new("Alpha"), Device::new("Beta"));
    let b_id = a.pair_with(&mut b);
    let big: Vec<u8> = (0..3_000_000u32).map(|n| (n.wrapping_mul(n) >> 7) as u8).collect();
    let paths = [a.file("big.bin", &big), a.file("empty.txt", b""), a.own("Trip")];
    a.file("Trip/day 1/Zoë.txt", b"hello");
    std::fs::create_dir(a.own("Trip/nothing here")).unwrap();
    a.send_files(&b_id, &paths);

    let asked = b.item("asking");
    assert_eq!(asked["names"], json!(["Trip", "big.bin", "empty.txt"]));
    assert_eq!((&asked["files"], &asked["size"]), (&json!(3), &json!(3_000_005)));
    a.item("waiting");
    assert!(b.downloads().is_empty());
    b.tell(json!({"do": "accept", "id": asked["id"]}));
    assert_eq!(a.end()["status"], "done");
    let done = b.end();
    assert_eq!((&done["status"], &done["done"]), (&json!("done"), &json!(3_000_005)));
    assert!(std::path::Path::new(done["saved"].as_str().unwrap()).exists());
    assert_eq!(b.downloads(), ["Trip", "big.bin", "empty.txt"]);
    assert!(b.got("big.bin") == big && b.got("empty.txt").is_empty());
    assert_eq!(b.got("Trip/day 1/Zoë.txt"), b"hello");
    assert!(b.folder.join("downloads/Trip/nothing here").is_dir());

    // Without asking from now on, into another folder, and several at once.
    let a_id = asked["device"].clone();
    b.tell(json!({"do": "alwaysAccept", "id": a_id, "on": true}));
    let other = b.folder.join("downloads/other");
    std::fs::create_dir(&other).unwrap();
    b.tell(json!({"do": "folder", "path": other}));
    (0..5).for_each(|_| a.send_files(&b_id, &paths[..1]));
    assert!((0..5).all(|_| a.end()["status"] == "done"));
    assert!((0..5).all(|_| b.end()["status"] == "done"));
    assert!(b.got("other/big.bin") == big && b.got("other/big (5).bin") == big);

    // One that was picked isn't made again, as it may be on a disk that isn't there.
    std::fs::remove_dir_all(&other).unwrap();
    a.send_files(&b_id, &paths[..1]);
    assert_eq!(a.end()["reason"], "Beta has no folder to save it in.");
    assert!(b.end()["reason"].as_str().unwrap().ends_with("it isn't there."));
    a.send_files(&b_id, &[a.own("gone")]);
    assert_eq!(a.end()["reason"], "gone could not be read: it isn't there.");
}

#[test]
fn either_side_can_stop_files() {
    let (mut a, mut b) = (Device::new("Alpha"), Device::new("Beta"));
    let b_id = a.pair_with(&mut b);
    let paths = [a.file("big.bin", &vec![7; 40_000_000])];
    // Before accepting.
    a.send_files(&b_id, &paths);
    let asked = b.item("asking");
    b.tell(json!({"do": "cancel", "id": asked["id"]}));
    assert_eq!(b.end()["status"], "cancelled");
    let failed = a.end();
    assert_eq!(failed["reason"], "Beta cancelled it.");
    a.tell(json!({"do": "again", "id": failed["id"]}));
    b.item("asking");
    let waiting = a.item("waiting");
    a.tell(json!({"do": "cancel", "id": waiting["id"]}));
    assert_eq!(a.end()["status"], "cancelled");
    assert_eq!(b.end()["reason"], "Alpha cancelled it.");

    // Halfway.
    b.tell(json!({"do": "alwaysAccept", "id": asked["device"], "on": true}));
    let halfway = |e: &Value| (e["event"] == "progress" && e["done"].as_u64() > Some(0)).then(|| e["id"].clone());
    a.send_files(&b_id, &paths);
    let id = b.wait("progress", halfway);
    b.tell(json!({"do": "cancel", "id": id}));
    assert_eq!(a.end()["reason"], "Beta cancelled it.");
    assert_eq!(b.end()["status"], "cancelled");
    a.send_files(&b_id, &paths);
    let id = a.wait("progress", halfway);
    a.tell(json!({"do": "cancel", "id": id}));
    assert_eq!(a.end()["status"], "cancelled");
    assert_eq!(b.end()["reason"], "Alpha cancelled it.");
    assert!(b.downloads().is_empty());
}

/// Two paired devices, and something in between that breaks the connection halfway.
fn broken_halfway(data: &[u8]) -> (Device, Device, String, Value) {
    let (mut a, mut b) = (Device::new("Alpha"), Device::new("Beta"));
    let b_id = a.pair_with(&mut b);
    let between = b.breaks_after(3_000_000);
    let pairings = a.folder.join("devices.json");
    a.link = None;
    let saved = std::fs::read_to_string(&pairings).unwrap().replace(&b.address(), &between);
    std::fs::write(&pairings, saved).unwrap();
    a.start("Alpha");
    a.send_files(&b_id, &[a.file("first.txt", b"1"), a.file("big.bin", data)]);
    let asked = b.item("asking");
    b.tell(json!({"do": "accept", "id": asked["id"]}));
    a.item("moving");
    a.item("paused");
    b.item("paused");
    assert_eq!(b.downloads(), ["big.bin.part", "first.txt"]);
    (a, b, b_id, asked["id"].clone())
}

#[test]
fn carries_on_after_a_break_and_a_restart() {
    let big: Vec<u8> = (0..5_000_000u32).map(|n| (n.wrapping_mul(n) >> 7) as u8).collect();
    let (mut a, mut b, b_id, _) = broken_halfway(&big);
    a.start("Alpha");
    b.start("Beta");
    for device in [&mut a, &mut b] {
        device.tell(json!({"do": "state"}));
        let items = device.wait("items", |e| e["items"].as_array().cloned());
        assert_eq!((items.len(), &items[0]["status"]), (1, &json!("paused")));
    }
    a.tell(json!({"do": "pair", "id": b_id, "name": "Beta", "address": b.address()}));
    // Without asking again, and without sending everything again.
    let first = b.wait("progress", |e| (e["event"] == "progress").then(|| e["done"].as_u64().unwrap()));
    assert!(first > 1_000_000, "{first}");
    assert_eq!(a.end()["status"], "done");
    assert_eq!(b.end()["status"], "done");
    assert!(b.got("big.bin") == big);
    assert_eq!(b.downloads(), ["big.bin", "first.txt"]);
    assert_eq!(b.folder.join("receiving").read_dir().unwrap().count(), 0);

    // Nothing is left to do after another restart.
    a.start("Alpha");
    a.tell(json!({"do": "state"}));
    assert_eq!(a.wait("items", |e| e["items"].as_array().cloned()), Vec::<Value>::new());
}

#[test]
fn can_be_cancelled_while_waiting() {
    let (mut a, mut b, b_id, id) = broken_halfway(&[7; 5_000_000]);
    b.tell(json!({"do": "cancel", "id": id}));
    assert_eq!(b.end()["status"], "cancelled");
    assert_eq!(b.downloads(), ["first.txt"]);
    a.tell(json!({"do": "pair", "id": b_id, "name": "Beta", "address": b.address()}));
    assert_eq!(a.end()["reason"], "Beta cancelled it.");

    // Their folders are the same as those of the next two.
    drop((a, b));
    let (mut a, _b, ..) = broken_halfway(&[7; 5_000_000]);
    a.tell(json!({"do": "state"}));
    let id = a.wait("items", |e| Some(e["items"][0]["id"].as_str()?.to_owned()));
    a.tell(json!({"do": "cancel", "id": id}));
    assert_eq!(a.end()["status"], "cancelled");
}

#[test]
fn pictures_arrive_without_asking_and_stay_out_of_downloads() {
    let mut computer = Device::new("pictures");
    let me = Hello { id: "ab".into(), name: "Phone".into(), ..Default::default() };
    let mut phone = Connection::call(&computer.address(), me, &Stop::default()).unwrap();
    assert!(phone.peer.can(link::PICTURES));
    phone.pair(|_, _| Ok(computer.pin().parse().unwrap())).unwrap();
    let until = |phone: &mut Connection, kind: &str| loop {
        let message: Value = phone.receive_as(Duration::from_secs(10)).unwrap();
        if message["type"] == kind {
            return message;
        }
    };

    let listed = json!({"path": "Picture.jpg", "size": 3});
    phone.send(&json!({"type": "files", "id": "01", "files": [listed], "picture": true})).unwrap();
    until(&mut phone, "accepted");
    phone.send_data(b"abc").unwrap();
    let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    phone.send(&json!({"type": "file-end", "hash": hash})).unwrap();
    until(&mut phone, "received");
    let saved: PathBuf = computer.wait("picture", |e| {
        let item = &e["item"];
        assert_ne!(item["status"], "asking");
        (item["status"] == "done" && item["picture"] == true).then(|| item["saved"].as_str().unwrap().into())
    });
    assert_eq!(saved, computer.folder.join("pictures").join("Picture.jpg"));
    assert_eq!(std::fs::read(saved).unwrap(), b"abc");
    assert!(!computer.folder.join("downloads").exists());

    // Other files can't get in that way.
    phone.send(&json!({"type": "files", "id": "02", "files": [listed, listed], "picture": true})).unwrap();
    assert_eq!(until(&mut phone, "ended")["reason"], "pictures can't take this as a picture.");
}

#[test]
fn a_phone_can_be_asked_for_a_picture() {
    let mut computer = Device::new("asks");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let me = Hello { id: "ab".into(), name: "Phone".into(), port, can: vec![link::TEXT.into(), link::CAMERA.into()], ..Default::default() };
    let mut call = Connection::call(&computer.address(), me.clone(), &Stop::default()).unwrap();
    let key = call.pair(|_, _| Ok(computer.pin().parse().unwrap())).unwrap();
    // It may still be saving that.
    computer.wait("paired phone", |e| (e["state"]["devices"][0]["camera"] == true).then_some(()));
    drop(call);

    for problem in [None, Some("Not now.")] {
        computer.tell(json!({"do": "askPicture", "to": "ab"}));
        let mut asked = Connection::answer(listener.accept().unwrap().0, me.clone(), &Stop::default()).unwrap();
        asked.authenticate(Some(key.to_vec()), |_| panic!("they are paired")).unwrap();
        let question: Value = asked.receive_as(Duration::from_secs(5)).unwrap();
        assert_eq!(question["type"], "ask-picture");
        asked
            .send(&match problem {
                None => json!({"type": "received", "id": question["id"]}),
                Some(why) => json!({"type": "ended", "id": question["id"], "reason": why}),
            })
            .unwrap();
        let answer = computer.wait("answer", |e| (e["event"] == "askedPicture").then(|| e.clone()));
        assert_eq!((&answer["name"], &answer["problem"]), (&json!("Phone"), &json!(problem)));
    }

    drop(listener);
    computer.tell(json!({"do": "askPicture", "to": "ab"}));
    let answer = computer.wait("answer", |e| (e["event"] == "askedPicture").then(|| e.clone()));
    assert!(answer["problem"].as_str().unwrap().starts_with("Phone can't be reached."));
}
