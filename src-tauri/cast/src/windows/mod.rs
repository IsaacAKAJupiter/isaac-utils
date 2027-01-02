//! What only works this way on Windows. `linux` has the same for Linux.

mod encoder;
mod monitors;
mod screen;
mod speakers;
mod stream;

use std::sync::Arc;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::*;
use windows::core::HSTRING;

pub use encoder::Controls;
pub use monitors::{ScreenPicture, identify, monitors, picture_at, thumbnails};
pub use speakers::Speakers;
pub use stream::stream;

use crate::caster::{DesktopState, EncoderState};
use crate::live::Live;
use crate::settings::Store;
use crate::signaling::Error;

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Error::Broken(e.to_string())
    }
}

/// Windows lets apps see any screen, so there is nothing to keep.
pub struct Screens;

impl Screens {
    pub fn new(_: &Arc<Store>, _: &Arc<Live>) -> Self {
        Screens
    }

    pub fn state(&self) -> Option<DesktopState> {
        None
    }

    pub fn pick_again(&self) {}

    pub fn close(&self) {}
}

/// A cast finds out by itself.
pub fn check_encoder() {}

pub fn encoder_state() -> EncoderState {
    EncoderState::Fine
}

/// While this lives, the app gets its turn on time even when the PC is busy.
pub struct UrgentProcess;

impl UrgentProcess {
    pub fn new() -> Self {
        let _ = unsafe { SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS) };
        UrgentProcess
    }
}

impl Drop for UrgentProcess {
    fn drop(&mut self) {
        let _ = unsafe { SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS) };
    }
}

/// While this lives, its thread gets its turn before others and sleeps exactly.
pub struct UrgentThread(HANDLE);

impl UrgentThread {
    pub fn new(task: &str) -> Self {
        unsafe {
            timeBeginPeriod(1);
            UrgentThread(AvSetMmThreadCharacteristicsW(&HSTRING::from(task), &mut 0).unwrap_or_default())
        }
    }
}

impl Drop for UrgentThread {
    fn drop(&mut self) {
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.0);
            timeEndPeriod(1);
        }
    }
}
