//! Ends a cast from another thread.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::signaling::Outgoing;

#[derive(Clone, Default)]
pub struct Stop(Arc<(Mutex<State>, Condvar)>);

#[derive(Default)]
struct State {
    stopped: bool,
    connection: Option<Outgoing>,
}

impl Stop {
    pub fn stop(&self) {
        let mut state = self.0.0.lock().unwrap();
        state.stopped = true;
        if let Some(connection) = state.connection.take() {
            connection.close();
        }
        self.0.1.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        self.0.0.lock().unwrap().stopped
    }

    /// Returns early, and true, when stopped.
    pub fn wait(&self, how_long: Duration) -> bool {
        let state = self.0.0.lock().unwrap();
        let (state, _) = self.0.1.wait_timeout_while(state, how_long, |s| !s.stopped).unwrap();
        state.stopped
    }

    /// Sets what stopping closes, so that nobody keeps waiting for an answer on it.
    pub fn closes(&self, connection: Option<Outgoing>) {
        let mut state = self.0.0.lock().unwrap();
        match connection {
            Some(connection) if state.stopped => connection.close(),
            connection => state.connection = connection,
        }
    }
}

#[test]
fn stops_waiting() {
    let stop = Stop::default();
    assert!(!stop.wait(Duration::from_millis(1)));
    let its = stop.clone();
    std::thread::spawn(move || its.stop());
    assert!(stop.wait(Duration::from_secs(10)));
}
