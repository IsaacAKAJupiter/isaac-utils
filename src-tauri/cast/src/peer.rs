//! Sends H.264 and Opus over WebRTC with our own timestamps.
//!
//! str0m does no networking of its own and has no threads: it takes packets and the time, and says what to send. So
//! whoever has news for it (a thread per network, the encoder, the sound) takes the lock, hands it over, and sends
//! whatever comes out.

use std::net::{IpAddr, UdpSocket};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

use crate::signaling::{Error, Message};

const SOUND_RATE: u32 = 48_000;

/// How packets with pictures are marked, the first time and when sent again.
const H264: u8 = 102;
const H264_AGAIN: u8 = 103;

/// No longer than this between looks at the clock. All that waits for it are reports and connection checks.
const TICK: Duration = Duration::from_millis(20);

/// How long a receiver may be silent, which normally sends something several times a second. str0m
/// would take 15 to 20 seconds, which its settings can't bring down enough.
const LOST_AFTER: Duration = Duration::from_secs(10);

pub enum PeerEvent {
    Connected,
    Lost,
    /// The receiver has missed too much and needs a full picture.
    KeyframeWanted,
    /// The fraction of video packets that got lost, about once a second.
    Loss(f32),
}

struct State {
    rtc: Rtc,
    pending: Option<SdpPendingOffer>,
    picture: Option<Mid>,
    sound: Mid,
    /// When the receiver last sent anything, once connected.
    heard: Option<Instant>,
}

pub struct Peer {
    state: Mutex<State>,
    sockets: Vec<UdpSocket>,
    on_event: Box<dyn Fn(PeerEvent) + Send + Sync>,
}

fn broken(e: impl std::fmt::Display) -> Error {
    Error::Broken(e.to_string())
}

impl Peer {
    /// Also returns the offer to send to the receiver. Lives until the last reference is dropped.
    pub fn new(
        picture: bool,
        on_event: impl Fn(PeerEvent) + Send + Sync + 'static,
    ) -> Result<(Arc<Peer>, Message), Error> {
        let now = Instant::now();
        let mut config =
            Rtc::builder().clear_codecs().enable_opus(true, false).set_stats_interval(Some(Duration::from_secs(1)));
        config.codec_config().add_h264(H264.into(), Some(H264_AGAIN.into()), true, 0x42e01f);
        let mut rtc = config.build(now);

        // No STUN or TURN servers: both devices are on the same network, so nothing leaves it.
        let mut sockets = Vec::new();
        for network in if_addrs::get_if_addrs()? {
            let ip = network.ip();
            if network.is_loopback() || !matches!(ip, IpAddr::V4(_)) {
                continue;
            }
            let Ok(socket) = UdpSocket::bind((ip, 0)) else { continue };
            socket.set_read_timeout(Some(TICK))?;
            rtc.add_local_candidate(Candidate::host(socket.local_addr()?, "udp").map_err(broken)?);
            sockets.push(socket);
        }

        let mut changes = rtc.sdp_api();
        let stream = || Some("cast".to_owned());
        let picture = picture
            .then(|| changes.add_media(MediaKind::Video, Direction::SendOnly, stream(), Some("screen".into()), None));
        let sound = changes.add_media(MediaKind::Audio, Direction::SendOnly, stream(), Some("sound".into()), None);
        let (offer, pending) = changes.apply().ok_or_else(|| broken("nothing to offer"))?;

        let peer = Arc::new(Peer {
            state: Mutex::new(State { rtc, pending: Some(pending), picture, sound, heard: None }),
            sockets,
            on_event: Box::new(on_event),
        });
        for i in 0..peer.sockets.len() {
            let peer = Arc::downgrade(&peer);
            std::thread::spawn(move || listen(peer, i));
        }
        Ok((peer, Message::Offer { sdp: offer.to_sdp_string() }))
    }

    pub fn answered(&self, sdp: &str) -> Result<(), Error> {
        self.with(|state| {
            let answer = SdpAnswer::from_sdp_string(sdp).map_err(broken)?;
            let Some(pending) = state.pending.take() else { return Ok(()) };
            state.rtc.sdp_api().accept_answer(pending, answer).map_err(broken)
        })
    }

    pub fn add_candidate(&self, candidate: &str) {
        // Leaves out kinds that aren't any use here, such as TCP ones.
        if let Ok(candidate) = Candidate::from_sdp_string(candidate) {
            self.with(|state| state.rtc.add_remote_candidate(candidate));
        }
    }

    /// Takes a whole encoded picture, and when it was captured.
    pub fn send_picture(&self, h264: &[u8], captured: Instant, timestamp: u32) {
        self.with(|state| {
            if let Some(mid) = state.picture {
                write(
                    &mut state.rtc,
                    mid,
                    Codec::H264,
                    h264,
                    captured,
                    MediaTime::new(timestamp.into(), Frequency::NINETY_KHZ),
                );
            }
        });
    }

    pub fn send_sound(&self, opus: &[u8], captured: Instant, timestamp: u32) {
        let rate = Frequency::new(SOUND_RATE).unwrap();
        self.with(|state| {
            write(&mut state.rtc, state.sound, Codec::Opus, opus, captured, MediaTime::new(timestamp.into(), rate))
        });
    }

    pub fn has_picture(&self) -> bool {
        self.state.lock().unwrap().picture.is_some()
    }

    /// Changes something, then sends and reports what comes of it.
    fn with<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.lock().unwrap();
        let result = change(&mut state);
        let mut events = Vec::new();
        while state.rtc.is_alive() {
            match state.rtc.poll_output() {
                // Anything to send, such as a picture, only comes out once it's given the time it asks for.
                Ok(Output::Timeout(due)) => {
                    let now = Instant::now();
                    if due > now {
                        break;
                    }
                    let _ = state.rtc.handle_input(Input::Timeout(now));
                }
                Ok(Output::Transmit(packet)) => {
                    if let Some(socket) = self.sockets.iter().find(|s| s.local_addr().is_ok_and(|a| a == packet.source))
                    {
                        // Fails while a network is down. WebRTC copes with lost packets.
                        let _ = socket.send_to(&packet.contents, packet.destination);
                    }
                }
                Ok(Output::Event(event)) => match event {
                    Event::Connected => {
                        state.heard = Some(Instant::now());
                        events.push(PeerEvent::Connected);
                    }
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => state.rtc.disconnect(),
                    Event::KeyframeRequest(_) => events.push(PeerEvent::KeyframeWanted),
                    Event::MediaEgressStats(stats) if Some(stats.mid) == state.picture => {
                        events.extend(stats.loss.map(PeerEvent::Loss));
                    }
                    _ => {}
                },
                Err(e) => {
                    eprintln!("cast: webrtc: {e}");
                    state.rtc.disconnect();
                }
            }
        }
        if state.heard.is_some() && !state.rtc.is_alive() {
            state.heard = None; // Says so only once.
            events.push(PeerEvent::Lost);
        }
        drop(state); // First, as the encoder may be waiting to send a picture while it's told about these.
        events.into_iter().for_each(&self.on_event);
        result
    }
}

fn write(rtc: &mut Rtc, mid: Mid, codec: Codec, data: &[u8], captured: Instant, time: MediaTime) {
    let Some(writer) = rtc.writer(mid) else { return };
    let Some(pt) = writer.payload_params().find(|p| p.spec().codec == codec).map(|p| p.pt()) else { return };
    if let Err(e) = writer.write(pt, captured, time, data) {
        eprintln!("cast: webrtc: {e}");
    }
}

fn listen(peer: Weak<Peer>, i: usize) {
    let mut buffer = [0; 2000];
    while let Some(peer) = peer.upgrade() {
        let socket = &peer.sockets[i];
        // Errors are timeouts, or Windows passing on that an earlier packet didn't arrive.
        let got = socket.recv_from(&mut buffer);
        let now = Instant::now();
        peer.with(|state| {
            if let (Ok((length, source)), Ok(destination)) = (got, socket.local_addr())
                && let Ok(contents) = buffer[..length].try_into()
            {
                let input = Input::Receive(now, Receive { proto: Protocol::Udp, source, destination, contents });
                if state.rtc.accepts(&input) {
                    let _ = state.rtc.handle_input(input);
                    state.heard = state.heard.map(|_| now);
                }
            }
            if state.heard.is_some_and(|heard| now.saturating_duration_since(heard) > LOST_AFTER) {
                state.rtc.disconnect();
            }
            let _ = state.rtc.handle_input(Input::Timeout(now));
        });
    }
}
