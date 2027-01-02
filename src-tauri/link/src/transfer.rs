//! Sends files over a connection, and receives them.
//!
//! The sender lists everything first, and the other side accepts or not. Then the files follow one after another, each
//! with its checksum at the end. Only when everything is saved does the receiver say that it arrived.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::connection::{Connection, Error, Listed, Message, News};
use crate::files::{Inbox, Listing, describe, millis};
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

/// `progress` gets how many bytes are sent so far, first with 0 once the other side has accepted.
pub fn send(
    c: &mut Connection,
    id: &str,
    what: &Listing,
    me: &str,
    stop: &Stop,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let files = what.files.iter().map(|(listed, _)| listed.clone()).collect();
    if !c.send_if_it_fits(&Message::Files { id: id.into(), files, folders: what.folders.clone() })? {
        let text = "That's too many files at once. Put them in a zip file first.";
        return Err(Trouble::Here(text.into(), String::new()));
    }
    wait(c, stop, || None, |m| (m == Message::Accepted { id: id.into() }).then_some(()))?;
    let mut sent = 0;
    progress(sent);
    let mut block = vec![0; BLOCK];
    for (listed, path) in &what.files {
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
            c.send_data(&block[..got])?;
            (left, sent) = (left - got as u64, sent + got as u64);
            progress(sent);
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

/// Saves accepted files, and returns where. `progress` gets how many bytes have arrived so far.
pub fn receive(
    c: &mut Connection,
    id: &str,
    (files, folders): (&[Listed], &[String]),
    to: &Path,
    me: &str,
    mut progress: impl FnMut(u64),
) -> Result<Vec<PathBuf>> {
    let failed = |e: std::io::Error| {
        let why = describe(&e);
        Trouble::Here(format!("Could not save it: {why}"), format!("{me} could not save it: {why}"))
    };
    let mut inbox = Inbox::new(to, files, folders).map_err(failed)?;
    c.send(&Message::Accepted { id: id.into() })?;
    let (mut got, mut said) = (0, Instant::now());
    for listed in files {
        inbox.start(listed).map_err(failed)?;
        let mut left = listed.size;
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
    inbox.close().map_err(failed)?;
    c.send(&Message::Received { id: id.into() })?;
    Ok(std::mem::take(&mut inbox.saved))
}

/// Tells the other side why it ends here, if it doesn't know.
pub fn end(c: &mut Connection, id: &str, why: &Trouble, me: &str, stop: &Stop) {
    let reason = match why {
        _ if stop.is_stopped() => format!("{me} cancelled it."),
        Trouble::Here(_, reason) if !reason.is_empty() => reason.clone(),
        _ => return,
    };
    if c.send(&Message::Ended { id: id.into(), reason }).is_ok() {
        c.hang_up();
    }
}
