//! Finds receivers on the network.

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use simple_dns::rdata::RData;
use simple_dns::{CLASS, Name, Packet, QCLASS, QTYPE, Question, TYPE};
use socket2::{Domain, Socket, Type};

const SERVICE: &str = "_isaacs-cast._tcp.local";
const EVERYONE: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub name: String,
    /// With its port.
    pub address: String,
}

/// Asks every network which receivers are there, and passes on what answers in time. Asking for direct replies, rather than joining the mDNS group, needs no opening in the firewall.
pub fn discover(wait: Duration, on_found: impl FnMut(Found)) -> io::Result<()> {
    let (to, found) = channel();
    for network in if_addrs::get_if_addrs()? {
        if let IpAddr::V4(ip) = network.ip()
            && !network.is_loopback()
        {
            let to = to.clone();
            // Some networks can't be asked, such as ones without a cable.
            std::thread::spawn(move || ask(ip, EVERYONE, wait, |f| drop(to.send(f))));
        }
    }
    drop(to);
    found.into_iter().for_each(on_found);
    Ok(())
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
    packet.questions.push(Question::new(
        Name::new_unchecked(SERVICE),
        QTYPE::TYPE(TYPE::PTR),
        QCLASS::CLASS(CLASS::IN),
        true,
    ));
    packet.build_bytes_vec().expect("always valid")
}

/// Finds the receivers in a reply. They answer for themselves, so the reply comes from their address.
fn read_reply(reply: &[u8], from: IpAddr) -> Vec<Found> {
    let Ok(packet) = Packet::parse(reply) else { return vec![] };
    let (mut ports, mut ids) = (BTreeMap::new(), BTreeMap::new());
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
                if let Some(Some(id)) = txt.attributes().remove("id") {
                    ids.insert(name, id);
                }
            }
            _ => {}
        }
    }
    let found = |(name, port): (String, u16)| {
        Some(Found { id: ids.remove(&name)?, name, address: SocketAddr::from((from, port)).to_string() })
    };
    ports.into_iter().filter_map(found).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use simple_dns::ResourceRecord;
    use simple_dns::rdata::{PTR, SRV, TXT};

    fn reply(name: &str, id: Option<&str>, port: u16) -> Vec<u8> {
        let service = Name::new_unchecked(SERVICE);
        let mut labels = vec![simple_dns::Label::new_unchecked(name.as_bytes())];
        labels.extend_from_slice(service.get_labels());
        let full = Name::new_with_labels(&labels);
        let record = |name: &Name<'static>, rdata| ResourceRecord::new(name.clone(), CLASS::IN, 120, rdata);
        let (full, service) = (full.into_owned(), service.into_owned());
        let mut packet = Packet::new_reply(0);
        packet.answers.push(record(&service, RData::PTR(PTR(full.clone()))));
        packet.additional_records.push(record(
            &full,
            RData::SRV(SRV { priority: 0, weight: 0, port, target: Name::new_unchecked("Android.local") }),
        ));
        let mut txt = TXT::new();
        if let Some(id) = id {
            txt.add_attribute("id", Some(id.as_bytes())).unwrap();
        }
        packet.additional_records.push(record(&full, RData::TXT(txt)));
        packet.build_bytes_vec_compressed().unwrap()
    }

    #[test]
    fn reads_names_as_people_write_them() {
        let from = IpAddr::from([192, 168, 1, 20]);
        let found = read_reply(&reply("Zoë's Pixel 9. (2)", Some("ab12"), 27800), from);
        assert_eq!(
            found,
            [Found { id: "ab12".into(), name: "Zoë's Pixel 9. (2)".into(), address: "192.168.1.20:27800".into() }]
        );
        assert!(read_reply(&reply("Older", None, 27800), from).is_empty());
        assert!(read_reply(b"nonsense", from).is_empty());
    }

    #[test]
    fn asks_and_hears_the_answer() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        let SocketAddr::V4(address) = receiver.local_addr().unwrap() else { unreachable!() };
        std::thread::spawn(move || {
            let mut question = [0; 500];
            let (length, from) = receiver.recv_from(&mut question).unwrap();
            let asked = Packet::parse(&question[..length]).unwrap();
            assert_eq!(asked.questions[0].qname.to_string(), SERVICE);
            assert!(asked.questions[0].unicast_response);
            receiver.send_to(&reply("TV", Some("cd34"), 1234), from).unwrap();
        });
        let mut found = vec![];
        ask(Ipv4Addr::LOCALHOST, address, Duration::from_millis(500), |f| found.push(f)).unwrap();
        assert_eq!((found[0].name.as_str(), found[0].address.as_str()), ("TV", "127.0.0.1:1234"));
    }
}
