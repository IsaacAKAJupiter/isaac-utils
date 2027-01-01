//! Keeps this and the separate app, Isaac's Simple Screencast, from casting at the same time.

use std::thread::JoinHandle;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::core::w;

use crate::stop::Stop;

pub struct OnlyOne {
    event: isize,
    stop: Stop,
    listening: Option<JoinHandle<()>>,
}

impl OnlyOne {
    /// Returns nothing if the other one is running. Calls `on_second` when it gets started later, and then quits itself.
    pub fn new(on_second: impl Fn() + Send + 'static) -> Option<OnlyOne> {
        let event = unsafe {
            let event = CreateEventW(None, false, false, w!("isaacs-simple-screencast")).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(event);
                return None;
            }
            event.0 as isize // Threads can't share it as a pointer.
        };
        let stop = Stop::default();
        let its = stop.clone();
        let listening = std::thread::spawn(move || {
            unsafe { WaitForSingleObject(HANDLE(event as _), INFINITE) };
            while !its.is_stopped() {
                on_second();
                unsafe { WaitForSingleObject(HANDLE(event as _), INFINITE) };
            }
        });
        Some(OnlyOne { event, stop, listening: Some(listening) })
    }
}

impl Drop for OnlyOne {
    fn drop(&mut self) {
        self.stop.stop();
        unsafe {
            let event = HANDLE(self.event as _);
            let _ = SetEvent(event);
            let _ = self.listening.take().unwrap().join();
            let _ = CloseHandle(event);
        }
    }
}
