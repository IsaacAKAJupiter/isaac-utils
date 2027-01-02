//! What the PC and a receiver say to each other during a cast, over a connection of `link`. The same as the companion
//! app's Message.kt.

use std::io;
use std::time::Duration;

use link::Connection;
use serde::{Deserialize, Serialize};

use crate::quality::Quality;

pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Message {
    /// From the sender: it wants to cast. From the receiver: it may.
    Cast {
        /// Carries on a cast that lost its connection.
        #[serde(default)]
        resuming: bool,
        /// What the receiver can show.
        #[serde(default)]
        supported: Vec<Quality>,
    },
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

/// Asks a paired receiver to cast to it. Returns what it can show.
pub fn ask(connection: &mut Connection, resuming: bool) -> Result<Vec<Quality>> {
    connection.send(&Message::Cast { resuming, supported: Vec::new() })?;
    match connection.receive_as(ANSWER_TIMEOUT)? {
        Message::Cast { supported, .. } => Ok(supported),
        _ => Err(Error::Broken("it didn't say what it can show".into())),
    }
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

impl From<link::Error> for Error {
    fn from(e: link::Error) -> Self {
        match e {
            link::Error::Rejected(text) => Error::Rejected(text),
            link::Error::Broken(text) => Error::Broken(text),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
