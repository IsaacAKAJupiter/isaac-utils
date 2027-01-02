//! Sends files over a connection, and receives them.
//!
//! The sender lists everything first, and the other side accepts or not. Then the files follow one after another, each
//! with its checksum at the end. If that broke off, the other side says how much it has already. Only when everything is saved does the receiver say that it arrived.

use std::fs::File;
use std::io::Read;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::connection::{Connection, Error, Message, News};
use crate::files::{Inbox, Listing, Offer, describe, millis};
use crate::stop::Stop;

/// How long the other side may say nothing before the connection counts as lost.
pub const PATIENCE: Duration = Duration::from_secs(15);
const SAY_SOMETHING_EVERY: Duration = Duration::from_secs(4);
const BLOCK: usize = 256 * 1024;

/// Why it ended. All but the last are meant for the user.
#[derive(Debug)]
pub enum Trouble {
    /// Something went wrong on this device. The second text is for the user of the other one.
    Here(String, String),
    /// The other side ended it, and says why.
    There(String),
    Connection(Error),
}

impl From<Error> for Trouble {
    fn from(e: Error) -> Self {
        Trouble::Connection(e)
    }
}

type Result<T> = std::result::Result<T, Trouble>;

fn broken<T>(text: &str) -> Result<T> {
    Err(Trouble::Connection(Error::Broken(text.into())))
}

/// Waits for something, while both sides keep showing that they're still there.
pub fn wait<T>(
    c: &mut Connection,
    stop: &Stop,
    mut is_ready: impl FnMut() -> Option<T>,
    mut is_wanted: impl FnMut(Message) -> Option<T>,
) -> Result<T> {
    let (mut heard, mut said) = (Instant::now(), Instant::now());
    loop {
        if stop.is_stopped() {
            return broken("stopped");
        }
        if let Some(ready) = is_ready() {
            return Ok(ready);
        }
        if c.has_news(Duration::from_millis(50))? {
            match c.receive(PATIENCE)? {
                Message::Ended { reason, .. } => return Err(Trouble::There(reason)),
                message => {
                    if let Some(wanted) = is_wanted(message) {
                        return Ok(wanted);
                    }
                }
            }
            heard = Instant::now();
        }
        if heard.elapsed() > PATIENCE {
            return broken("it went silent");
        }
        if said.elapsed() > SAY_SOMETHING_EVERY {
            c.send(&Message::StillHere)?;
            said = Instant::now();
        }
    }
}

/// `progress` gets how many bytes are sent so far, for the first time once the other side has accepted.
pub fn send(
    c: &mut Connection,
    id: &str,
    what: &Listing,
    me: &str,
    stop: &Stop,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let files = what.files.iter().map(|(listed, _)| listed.clone()).collect();
    if !c.send_if_it_fits(&Message::Files { id: id.into(), files, folders: what.folders.clone(), picture: false })? {
        let text = "That's too many files at once. Put them in a zip file first.";
        return Err(Trouble::Here(text.into(), String::new()));
    }
    let answer = wait(c, stop, || None, |m| match m {
        Message::Accepted { id: its, complete, partial } if its == id => Some(Some((complete, partial))),
        // It has everything, but the connection broke before this side heard it.
        Message::Received { id: its } if its == id => Some(None),
        _ => None,
    })?;
    let Some((complete, mut partial)) = answer else { return Ok(()) };
    if complete > what.files.len() || what.files.get(complete).map_or(0, |(f, _)| f.size) < partial {
        return broken("it says that it has more than there is");
    }
    let mut sent = what.files[..complete].iter().map(|(f, _)| f.size).sum::<u64>() + partial;
    progress(sent);
    let mut said = Instant::now();
    let mut block = vec![0; BLOCK];
    for (listed, path) in &what.files[complete..] {
        let failed = |why: &str| {
            let name = &listed.path;
            Trouble::Here(format!("{name} could not be read: {why}"), format!("{me} could not read {name}."))
        };
        let changed = || {
            let text = format!("{} changed while it was sent.", listed.path);
            Trouble::Here(text.clone(), text)
        };
        let mut file = File::open(path).map_err(|e| failed(&describe(&e)))?;
        let (mut hash, mut left) = (Sha256::new(), listed.size);
        while left > 0 {
            let most = left.min(BLOCK as u64) as usize;
            let got = file.read(&mut block[..most]).map_err(|e| failed(&describe(&e)))?;
            if got == 0 {
                return Err(changed());
            }
            hash.update(&block[..got]);
            left -= got as u64;
            // What is there already only counts for the checksum.
            let skipped = partial.min(got as u64);
            partial -= skipped;
            if skipped < got as u64 {
                c.send_data(&block[skipped as usize..got])?;
                sent += got as u64 - skipped;
                progress(sent);
            } else if said.elapsed() > SAY_SOMETHING_EVERY {
                c.send(&Message::StillHere)?;
                said = Instant::now();
            }
            if stop.is_stopped() {
                return broken("stopped");
            }
            while c.has_news(Duration::ZERO)? {
                if let Message::Ended { reason, .. } = c.receive(PATIENCE)? {
                    return Err(Trouble::There(reason));
                }
            }
        }
        let now = file.metadata().map_err(|e| failed(&describe(&e)))?;
        if now.len() != listed.size || now.modified().map(millis).unwrap_or_default() != listed.modified {
            return Err(changed());
        }
        c.send(&Message::FileEnd { hash: hex::encode(hash.finalize()) })?;
    }
    wait(c, stop, || None, |m| (m == Message::Received { id: id.into() }).then_some(()))
}

/// Saves accepted files. `progress` gets how many bytes have arrived so far.
pub fn receive(
    c: &mut Connection,
    id: &str,
    offer: &Offer,
    inbox: &mut Inbox,
    me: &str,
    stop: &Stop,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let failed = |e: std::io::Error| {
        let why = describe(&e);
        Trouble::Here(format!("Could not save it: {why}"), format!("{me} could not save it: {why}"))
    };
    let complete = inbox.complete();
    let mut got: u64 = offer.files[..complete].iter().map(|f| f.size).sum();
    let mut said = Instant::now();
    let mut partial = 0;
    for (number, listed) in offer.files.iter().enumerate().skip(complete) {
        // Checking what is there already can take a while.
        let mut lost = None;
        let started = inbox.start(listed, &mut || {
            if said.elapsed() > SAY_SOMETHING_EVERY {
                lost = c.send(&Message::StillHere).err();
                said = Instant::now();
            }
            lost.is_none() && !stop.is_stopped()
        });
        if let Some(e) = lost {
            return Err(e.into());
        }
        if stop.is_stopped() {
            return broken("stopped");
        }
        if number == complete {
            partial = started.map_err(failed)?;
            c.send(&Message::Accepted { id: id.into(), complete, partial })?;
            got += partial;
            progress(got);
        } else {
            started.map_err(failed)?;
        }
        let mut left = listed.size - if number == complete { partial } else { 0 };
        loop {
            // The sender may be far ahead, with everything already on its way.
            if said.elapsed() > SAY_SOMETHING_EVERY {
                c.send(&Message::StillHere)?;
                said = Instant::now();
            }
            match c.next(PATIENCE)? {
                News::Data(data) if data.len() as u64 <= left => {
                    inbox.write(&data).map_err(failed)?;
                    (left, got) = (left - data.len() as u64, got + data.len() as u64);
                    progress(got);
                }
                News::Data(_) => return broken("it sent more than it said"),
                News::Message(Message::FileEnd { hash }) if left == 0 => {
                    if inbox.finish(&hash).map_err(failed)? {
                        break;
                    }
                    let text = format!("{} was damaged on the way.", listed.path);
                    return Err(Trouble::Here(text.clone(), text));
                }
                News::Message(Message::FileEnd { .. }) => return broken("it sent less than it said"),
                News::Message(Message::Ended { reason, .. }) => return Err(Trouble::There(reason)),
                News::Message(_) => {}
            }
        }
    }
    if complete == offer.files.len() {
        c.send(&Message::Accepted { id: id.into(), complete, partial })?;
    }
    inbox.close().map_err(failed)
}

/// Tells the other side why it ends here, if it doesn't know.
pub fn end(c: &mut Connection, id: &str, why: &Trouble, me: &str, cancelled: bool) {
    let reason = match why {
        _ if cancelled => format!("{me} cancelled it."),
        Trouble::Here(_, reason) if !reason.is_empty() => reason.clone(),
        _ => return,
    };
    if c.send(&Message::Ended { id: id.into(), reason }).is_ok() {
        c.hang_up(Duration::from_secs(5));
    }
}
