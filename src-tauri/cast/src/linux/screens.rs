//! Keeps the screen that the desktop shares, so that it only asks when it has to.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

use crate::caster::DesktopState;
use crate::live::Live;
use crate::settings::Store;
use crate::signaling::{Error, Result};

use super::portal::Share;

pub struct Screens {
    store: Arc<Store>,
    live: Arc<Live>,
    /// The screen of the current cast, also while that is paused or reconnects.
    share: Mutex<Option<Share>>,
    picking: AtomicBool,
    pick_again: AtomicBool,
}

impl Screens {
    pub fn new(store: &Arc<Store>, live: &Arc<Live>) -> Self {
        Screens {
            store: store.clone(),
            live: live.clone(),
            share: Mutex::default(),
            picking: AtomicBool::new(false),
            pick_again: AtomicBool::new(false),
        }
    }

    pub fn state(&self) -> Option<DesktopState> {
        Some(DesktopState { picking: self.picking.load(SeqCst), remembers: self.store.get(|s| s.screen.is_some()) })
    }

    /// Asks the user for a screen instead of using the same one.
    pub fn pick_again(&self) {
        self.store.change(|s| s.screen = None);
        self.pick_again.store(true, SeqCst);
        self.live.show();
    }

    /// Whether the screen being cast is no longer the right one.
    pub fn is_outdated(&self) -> bool {
        self.pick_again.load(SeqCst)
    }

    /// Calls `show` with the shared screen, after asking for one if needed. `show` returns whether any picture came. Does
    /// nothing once `go_on` says no.
    pub fn with_share(&self, go_on: impl Fn() -> bool, show: impl FnOnce(&Share) -> (bool, Result<()>)) -> Result<()> {
        let mut kept = self.share.lock().unwrap();
        if self.pick_again.swap(false, SeqCst) {
            *kept = None;
        }
        let is_new = kept.is_none();
        if is_new {
            self.show_picking(true);
            let token = self.store.get(|s| s.screen.clone());
            let share = Share::ask(token.as_deref(), go_on);
            self.show_picking(false);
            let Some(share) = share? else { return Ok(()) };
            self.store.change(|s| s.screen = share.token.clone());
            self.live.show();
            *kept = Some(share);
        }
        let Some(share) = &*kept else { return Ok(()) };
        let (any, result) = show(share);
        if let Err(e) = result {
            *kept = None; // Starts over with the same screen, if the desktop remembers it.
            // Asking over and over wouldn't help if it never works.
            return Err(if is_new && !any { Error::Rejected(format!("The screen can't be cast: {e}")) } else { e });
        }
        Ok(())
    }

    /// Lets the desktop stop sharing.
    pub fn close(&self) {
        *self.share.lock().unwrap() = None;
    }

    fn show_picking(&self, picking: bool) {
        self.picking.store(picking, SeqCst);
        self.live.show();
    }
}
