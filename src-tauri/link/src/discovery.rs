//! Finds other devices on the network, and lets them find this one (mDNS).

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use if_addrs::{IfAddr, Ifv4Addr};
use simple_dns::rdata::{A, PTR, RData, SRV, TXT};
use simple_dns::{CLASS, Label, Name, Packet, QCLASS, QTYPE, Question, ResourceRecord, TYPE};
use socket2::{Domain, Socket, Type};

use crate::connection::{clean_name, shorten};
use crate::stop::Stop;

const SERVICE: &str = "_isaac-utils._tcp.local";
const PORT: u16 = 5353;
const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const EVERYONE: SocketAddrV4 = SocketAddrV4::new(GROUP, PORT);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub name: String,
    /// With its port.
    pub address: String,
    /// What it can do, such as `TEXT`.
    pub can: Vec<String>,
}

impl Found {
    pub fn can(&self, what: &str) -> bool {
        self.can.iter().any(|can| can == what)
    }
}

/// Every network this device is on, except with itself.
pub fn networks() -> Vec<Ifv4Addr> {
    let all = if_addrs::get_if_addrs().unwrap_or_default();
    let usable = |i: if_addrs::Interface| match i.addr {
        IfAddr::V4(v4) if !v4.ip.is_loopback() => Some(v4),
        _ => None,
    };
    all.into_iter().filter_map(usable).collect()
}

/// Asks every network which devices are there, and passes on what answers in time. Asking for direct replies, rather than
/// joining the mDNS group, needs no opening in the firewall.
pub fn discover(wait: Duration, on_found: impl FnMut(Found)) {
    let (to, found) = channel();
    for network in networks() {
        let to = to.clone();
        // Some networks can't be asked, such as ones without a cable.
        std::thread::spawn(move || ask(network.ip, EVERYONE, wait, |f| drop(to.send(f))));
    }
    drop(to);
    found.into_iter().for_each(on_found);
}

fn ask(from: Ipv4Addr, whom: SocketAddrV4, wait: Duration, mut on_found: impl FnMut(Found)) -> io::Result<()> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
    socket.set_multicast_if_v4(&from)?;
    socket.bind(&SocketAddrV4::new(from, 0).into())?;
    let socket: UdpSocket = socket.into();
    socket.set_read_timeout(Some(Duration::from_millis(100)))?;
    let question = question();
    let (end, mut next) = (Instant::now() + wait, Instant::now());
    let mut reply = [0; 9000];
    while Instant::now() < end {
        // More than once, as Wi-Fi easily loses these.
        if Instant::now() >= next {
            socket.send_to(&question, whom)?;
            next += Duration::from_secs(1);
        }
        // Errors are timeouts, or Windows passing on that the question didn't arrive.
        if let Ok((length, from)) = socket.recv_from(&mut reply) {
            read_reply(&reply[..length], from.ip()).into_iter().for_each(&mut on_found);
        }
    }
    Ok(())
}

fn question() -> Vec<u8> {
    let mut packet = Packet::new_query(0);
    let service = Name::new_unchecked(SERVICE);
    packet.questions.push(Question::new(service, QTYPE::TYPE(TYPE::PTR), QCLASS::CLASS(CLASS::IN), true));
    packet.build_bytes_vec().expect("always valid")
}

/// Finds the devices in a reply. They answer for themselves, so the reply comes from their address.
fn read_reply(reply: &[u8], from: IpAddr) -> Vec<Found> {
    let Ok(packet) = Packet::parse(reply) else { return vec![] };
    let (mut ports, mut about) = (BTreeMap::new(), BTreeMap::new());
    for record in packet.answers.iter().chain(&packet.additional_records) {
        // Not through Display, which puts a backslash before dots.
        let mut labels = record.name.as_bytes().map(|l| String::from_utf8_lossy(l).into_owned());
        let Some(name) = labels.next() else { continue };
        let service: Vec<_> = labels.collect();
        if !service.join(".").eq_ignore_ascii_case(SERVICE) {
            continue;
        }
        match &record.rdata {
            RData::SRV(srv) => drop(ports.insert(name, srv.port)),
            RData::TXT(txt) => {
                let mut said = txt.attributes();
                if let Some(Some(id)) = said.remove("id") {
                    let can = said.remove("can").flatten().unwrap_or_default();
                    let can: Vec<_> = can.split(',').filter(|c| !c.is_empty()).map(String::from).collect();
                    about.insert(name, (id, can));
                }
            }
            _ => {}
        }
    }
    let found = |(name, port): (String, u16)| {
        let address = SocketAddr::from((from, port)).to_string();
        let (id, can) = about.remove(&name)?;
        Some(Found { id, name: clean_name(&name), address, can })
    };
    ports.into_iter().filter_map(found).collect()
}

/// How this device answers.
#[derive(Clone)]
pub struct Answer {
    pub id: String,
    pub name: String,
    pub port: u16,
    pub can: Vec<String>,
}

/// Answers whoever looks for devices, until stopped.
pub fn answer(who: &Answer, stop: &Stop) -> io::Result<()> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
    // The system and other apps use the same port.
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into())?;
    let socket: UdpSocket = socket.into();
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    let (mut on, mut looked): (Vec<Ifv4Addr>, Option<Instant>) = (vec![], None);
    let mut question = [0; 9000];
    while !stop.is_stopped() {
        // Networks come and go.
        if looked.is_none_or(|at| at.elapsed() > Duration::from_secs(10)) {
            let now = networks();
            on.iter().filter(|n| !now.contains(n)).for_each(|n| drop(socket.leave_multicast_v4(&GROUP, &n.ip)));
            // Joining again fails, which is fine.
            now.iter().for_each(|n| drop(socket.join_multicast_v4(&GROUP, &n.ip)));
            (on, looked) = (now, Some(Instant::now()));
        }
        // Errors are timeouts, or Windows passing on that an answer didn't arrive.
        let Ok((length, SocketAddr::V4(from))) = socket.recv_from(&mut question) else { continue };
        let Some((reply, directly)) = reply_to(&question[..length], from, who, &on) else { continue };
        if directly {
            let _ = socket.send_to(&reply, from);
        } else {
            for network in on.iter().filter(|n| is_on(n, *from.ip())) {
                let _ = socket2::SockRef::from(&socket).set_multicast_if_v4(&network.ip);
                let _ = socket.send_to(&reply, EVERYONE);
            }
        }
    }
    Ok(())
}

fn is_on(network: &Ifv4Addr, ip: Ipv4Addr) -> bool {
    let mask = u32::from(network.netmask);
    u32::from(network.ip) & mask == u32::from(ip) & mask
}

/// The reply to a question for devices like this one, and whether to send it only to whoever asked.
fn reply_to(question: &[u8], from: SocketAddrV4, who: &Answer, on: &[Ifv4Addr]) -> Option<(Vec<u8>, bool)> {
    let asked = Packet::parse(question).ok()?;
    if asked.has_flags(simple_dns::PacketFlag::RESPONSE) {
        return None;
    }
    let for_us = |q: &&Question| {
        matches!(q.qtype, QTYPE::TYPE(TYPE::PTR) | QTYPE::ANY) && q.qname.to_string().eq_ignore_ascii_case(SERVICE)
    };
    let wanted = asked.questions.iter().find(for_us)?;
    // Simple askers use another port. They want their own question back, and mustn't keep the answer for long.
    let simple = from.port() != PORT;
    let seconds = if simple { 10 } else { 120 };

    let service = Name::new_unchecked(SERVICE);
    let mut labels = vec![Label::new_unchecked(shorten(&who.name, 63).as_bytes())];
    labels.extend_from_slice(service.get_labels());
    let full = Name::new_with_labels(&labels);
    let host = format!("isaac-utils-{}.local", who.id);
    let host = Name::new(&host).ok()?;
    let record = |name: &Name<'_>, data| ResourceRecord::new(name.clone().into_owned(), CLASS::IN, seconds, data);

    let mut packet = Packet::new_reply(if simple { asked.id() } else { 0 });
    if simple {
        packet.questions.push(wanted.clone());
    }
    packet.answers.push(record(&service, RData::PTR(PTR(full.clone()))));
    let srv = SRV { priority: 0, weight: 0, port: who.port, target: host.clone() };
    packet.additional_records.push(record(&full, RData::SRV(srv)));
    let mut txt = TXT::new();
    txt.add_attribute("id", Some(who.id.as_bytes())).ok()?;
    let can = who.can.join(",");
    txt.add_attribute("can", Some(can.as_bytes())).ok()?;
    packet.additional_records.push(record(&full, RData::TXT(txt)));
    // The address on the network that they share, so that they don't try one that they can't reach.
    for network in on.iter().filter(|n| is_on(n, *from.ip())) {
        packet.additional_records.push(record(&host, RData::A(A { address: network.ip.into() })));
    }
    Some((packet.build_bytes_vec_compressed().ok()?, simple || wanted.unicast_response))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(name: &str) -> Answer {
        Answer { id: "ab12".into(), name: name.into(), port: 27800, can: vec!["text".into(), "files".into()] }
    }

    fn network(ip: [u8; 4]) -> Ifv4Addr {
        Ifv4Addr { ip: ip.into(), netmask: [255, 255, 255, 0].into(), broadcast: None, prefixlen: 24 }
    }

    #[test]
    fn understands_its_own_answers() {
        let on = [network([192, 168, 1, 20]), network([10, 0, 0, 2])];
        let asker = SocketAddrV4::new([192, 168, 1, 30].into(), 50000);
        for name in ["Zoë's PC. (2)", "DESKTOP-1"] {
            let (reply, directly) = reply_to(&question(), asker, &who(name), &on).unwrap();
            assert!(directly);
            let found = read_reply(&reply, [192, 168, 1, 20].into());
            let address = "192.168.1.20:27800".to_string();
            let can = vec!["text".into(), "files".into()];
            assert_eq!(found, [Found { id: "ab12".into(), name: name.into(), address, can }]);
            // Only the address that the asker can reach.
            let packet = Packet::parse(&reply).unwrap();
            let addresses = packet.additional_records.iter().filter(|r| matches!(r.rdata, RData::A(_)));
            assert_eq!(addresses.count(), 1);
            assert_eq!(packet.questions.len(), 1);
        }
        // Answering doesn't fail on a long name.
        let (reply, _) = reply_to(&question(), asker, &who(&"ë".repeat(60)), &on).unwrap();
        assert_eq!(read_reply(&reply, [192, 168, 1, 20].into())[0].name, "ë".repeat(31));
    }

    #[test]
    fn answers_everyone_if_asked_to() {
        let mut packet = Packet::new_query(0);
        let service = Name::new_unchecked("_Isaac-Utils._tcp.local");
        packet.questions.push(Question::new(service, QTYPE::TYPE(TYPE::PTR), QCLASS::CLASS(CLASS::IN), false));
        let asker = SocketAddrV4::new([192, 168, 1, 30].into(), PORT);
        let (reply, directly) = reply_to(&packet.build_bytes_vec().unwrap(), asker, &who("PC"), &[]).unwrap();
        assert!(!directly);
        assert!(Packet::parse(&reply).unwrap().questions.is_empty());
    }

    #[test]
    fn stays_quiet_otherwise() {
        let asker = SocketAddrV4::new([192, 168, 1, 30].into(), PORT);
        let (reply, _) = reply_to(&question(), asker, &who("PC"), &[]).unwrap();
        let mut other = Packet::new_query(0);
        let service = Name::new_unchecked("_isaacs-cast._tcp.local");
        other.questions.push(Question::new(service, QTYPE::TYPE(TYPE::PTR), QCLASS::CLASS(CLASS::IN), true));
        for packet in [&reply[..], &other.build_bytes_vec().unwrap(), b"nonsense"] {
            assert!(reply_to(packet, asker, &who("PC"), &[]).is_none());
        }
        assert!(read_reply(b"nonsense", [127, 0, 0, 1].into()).is_empty());
    }

    #[test]
    fn asks_and_hears_the_answer() {
        let device = UdpSocket::bind("127.0.0.1:0").unwrap();
        let SocketAddr::V4(address) = device.local_addr().unwrap() else { unreachable!() };
        std::thread::spawn(move || {
            let mut question = [0; 500];
            let (length, SocketAddr::V4(from)) = device.recv_from(&mut question).unwrap() else { unreachable!() };
            device.send_to(&reply_to(&question[..length], from, &who("PC"), &[]).unwrap().0, from).unwrap();
        });
        let mut found = vec![];
        ask(Ipv4Addr::LOCALHOST, address, Duration::from_millis(500), |f| found.push(f)).unwrap();
        assert_eq!((found[0].name.as_str(), found[0].address.as_str()), ("PC", "127.0.0.1:27800"));
    }
}
