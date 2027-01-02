//! One connection to a receiver, over which the picture and sound go.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use link::{Connection, Stop};

use crate::live::Live;
use crate::peer::{Peer, PeerEvent};
use crate::picture::{self, Adapting};
use crate::quality::Quality;
use crate::signaling::{ANSWER_TIMEOUT, Error, Message};
use crate::sound;
use crate::system::{Screens, UrgentProcess};

#[derive(Clone)]
pub enum End {
    /// The user stopped it here.
    Here,
    /// The user stopped it on the receiver.
    There,
    Failed(Error),
}

/// What the caster wants to know and decides during a cast.
pub trait Watcher: Sync {
    fn connected(&self);
    /// What to send at instead of `wanted`, if the receiver couldn't keep up with that before.
    fn limit(&self, wanted: Quality) -> Option<Quality>;
    fn struggles(&self, wanted: Quality, now: Quality);
    fn sending(&self, quality: Quality, reduced: bool);
}

/// What the threads of a cast share.
pub struct Cast {
    pub live: Arc<Live>,
    pub supported: Vec<Quality>,
    pub adapting: Mutex<Option<Adapting>>,
    /// Pictures made since the start, and how many the receiver showed in the last second.
    pub made: AtomicU32,
    pub shown: AtomicU32,
    stop: Stop,
    ended: OnceLock<End>,
}

impl Cast {
    pub fn goes_on(&self) -> bool {
        self.ended.get().is_none() && !self.stop.is_stopped()
    }

    pub fn end(&self, why: End) {
        let _ = self.ended.set(why); // The first reason counts.
    }

    fn lost(&self, why: &str) {
        self.end(End::Failed(Error::Broken(why.into())));
    }

    fn on_event(&self, event: PeerEvent) {
        let adapting = self.adapting.lock().unwrap();
        let result = match event {
            PeerEvent::KeyframeWanted => adapting.as_ref().map(Adapting::keyframe),
            PeerEvent::Loss(lost) => adapting.as_ref().map(|a| a.adapt(lost)),
            PeerEvent::Lost => {
                self.lost("the receiver went silent");
                None
            }
            PeerEvent::Connected => None,
        };
        if let Some(Err(e)) = result {
            eprintln!("cast: encoder: {e}");
        }
    }

    /// Handles what the receiver says, and tells it what `to_say` brings, until the cast ends.
    fn listen(&self, c: &mut Connection, to_say: Receiver<Message>, peer: &Peer) {
        while self.goes_on() {
            let said = to_say.try_iter().try_for_each(|message| c.send(&message));
            match said.and_then(|()| c.has_news(Duration::from_millis(20))) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => return self.end(End::Failed(e.into())),
            }
            match c.receive_as(ANSWER_TIMEOUT) {
                Ok(Message::Answer { sdp }) => {
                    if peer.has_picture() && !sdp.contains("H264") {
                        let text = format!("{} can't show this kind of video (H.264).", c.peer.name);
                        return self.end(End::Failed(Error::Rejected(text)));
                    }
                    if let Err(e) = peer.answered(&sdp) {
                        return self.end(End::Failed(e));
                    }
                }
                Ok(Message::Candidate { candidate, .. }) => peer.add_candidate(&candidate),
                Ok(Message::Playback { fps }) => self.shown.store(fps, Relaxed),
                Ok(Message::Pause { on }) => self.live.edit(|c| c.paused = on),
                Ok(Message::Bye) => return self.end(End::There),
                Ok(_) => {}
                Err(e) => return self.end(End::Failed(e.into())),
            }
        }
    }
}

/// Sends the sound, and the screen if `picture` is set, to a receiver that has let us in, until something ends it.
pub fn cast(
    stop: &Stop,
    mut connection: Connection,
    supported: Vec<Quality>,
    picture: Option<&Screens>,
    live: &Arc<Live>,
    watcher: &impl Watcher,
) -> End {
    let cast = Arc::new(Cast {
        live: live.clone(),
        supported,
        adapting: Mutex::default(),
        made: AtomicU32::new(0),
        shown: AtomicU32::new(0),
        stop: stop.clone(),
        ended: OnceLock::new(),
    });
    let (to, connected) = sync_channel(1);
    let its = cast.clone();
    let made = Peer::new(picture.is_some(), move |event| {
        if let PeerEvent::Connected = event {
            let _ = to.try_send(());
        }
        its.on_event(event);
    });
    let peer = match made.and_then(|(peer, offer)| Ok(connection.send(&offer).map(|()| peer)?)) {
        Ok(peer) => peer,
        Err(e) => return End::Failed(e),
    };
    let (out, to_say) = channel();
    std::thread::scope(|scope| {
        scope.spawn(|| cast.listen(&mut connection, to_say, &peer));
        send(&cast, &peer, &out, &connected, picture, watcher);
    });
    let end = if stop.is_stopped() { End::Here } else { cast.ended.get().cloned().unwrap_or(End::Here) };
    if matches!(end, End::Here | End::Failed(Error::Rejected(_))) && connection.send(&Message::Bye).is_ok() {
        connection.hang_up(Duration::from_secs(1));
    }
    end
}

fn send(
    cast: &Arc<Cast>,
    peer: &Arc<Peer>,
    out: &Sender<Message>,
    connected: &Receiver<()>,
    picture: Option<&Screens>,
    watcher: &impl Watcher,
) {
    let asked = Instant::now();
    while connected.recv_timeout(Duration::from_millis(50)).is_err() {
        if !cast.goes_on() {
            return;
        }
        if asked.elapsed() > Duration::from_secs(15) {
            return cast.lost("the video connection didn't come about");
        }
    }
    watcher.connected();
    let _urgent = UrgentProcess::new();
    std::thread::scope(|scope| {
        scope.spawn(|| send_sound(cast, peer, picture.is_some()));
        if let Some(screens) = picture {
            scope.spawn(|| picture::send(cast, peer, screens, watcher));
        }
        // Keeps the receiver up to date on whether the cast is paused.
        let mut told = None;
        while cast.goes_on() {
            let paused = cast.live.get().paused;
            if told != Some(paused) {
                told = Some(paused);
                let _ = out.send(Message::Pause { on: paused });
            }
            cast.stop.wait(Duration::from_millis(50));
        }
    });
}

fn send_sound(cast: &Cast, peer: &Peer, picture: bool) {
    let mut timestamp = 0u32;
    let send = |opus: &[u8]| {
        timestamp = timestamp.wrapping_add(sound::FRAME as u32);
        let now = cast.live.get();
        if !now.paused && (now.sound || !picture) {
            peer.send_sound(opus, Instant::now(), timestamp);
        }
    };
    match sound::capture(send, || cast.goes_on()) {
        // The picture is still worth it.
        Err(Error::Rejected(text)) if picture => eprintln!("cast: sound: {text}"),
        Err(e) => cast.end(End::Failed(e)),
        Ok(()) => {}
    }
}
