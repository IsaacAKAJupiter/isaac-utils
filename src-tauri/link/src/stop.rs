//! Ends something from another thread.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Clone, Default)]
pub struct Stop(Arc<(Mutex<bool>, Condvar)>);

impl Stop {
    pub fn stop(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        *self.0.0.lock().unwrap()
    }

    /// Returns early, and true, when stopped.
    pub fn wait(&self, how_long: Duration) -> bool {
        let stopped = self.0.0.lock().unwrap();
        *self.0.1.wait_timeout_while(stopped, how_long, |stopped| !*stopped).unwrap().0
    }
}
