//! Actions are what a tool can do from a shortcut, the tray menu or the command line.
//! The frontend's tool registry owns the list and runs them. This only passes on which one was asked for.

use serde::Deserialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

/// Put before an action's ID to get its tray menu ID.
pub const MENU_PREFIX: &str = "action:";

/// Requested actions that the frontend hasn't picked up yet. Kept, so that one asked for during startup isn't lost.
#[derive(Default)]
pub struct Pending(Mutex<Vec<String>>);

#[derive(Deserialize)]
pub struct TrayAction {
    pub id: String,
    pub name: String,
}

/// Finds the action in `--action <id>` or `--action=<id>`.
pub fn from_args<S: AsRef<str>>(args: &[S]) -> Option<String> {
    let mut args = args.iter().map(|arg| arg.as_ref());
    while let Some(arg) = args.next() {
        let id = match arg.strip_prefix("--action") {
            Some("") => args.next(),
            Some(rest) => rest.strip_prefix('='),
            None => None,
        };
        if let Some(id) = id {
            return Some(id.to_string()).filter(|id| !id.is_empty());
        }
    }

    None
}

/// Asks the frontend to run an action.
pub fn request(app: &AppHandle, id: String) {
    app.state::<Pending>().0.lock().unwrap().push(id);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.emit("e_action", ());
    }
}

/// Returns the requested actions, each only once.
#[tauri::command]
pub fn c_take_actions(pending: State<Pending>) -> Vec<String> {
    std::mem::take(&mut *pending.0.lock().unwrap())
}

/// Opening the tray menu takes the focus, but an action may need the text selected in the app used before that.
#[cfg(windows)]
pub fn focus_previous_app() {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowLongW, GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, SetForegroundWindow, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
    };

    // Called from the front window to the back one, until it returns false.
    unsafe extern "system" fn try_focus(window: HWND, _: LPARAM) -> BOOL {
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        // Windows keeps some closed store apps around as visible but cloaked.
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        );
        let usable = process != std::process::id()
            && cloaked == 0
            && IsWindowVisible(window).as_bool()
            && !IsIconic(window).as_bool()
            && GetWindowTextLengthW(window) > 0
            && GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0;
        if usable {
            let _ = SetForegroundWindow(window);
        }
        (!usable).into()
    }

    // It reports stopping early as an error.
    let _ = unsafe { EnumWindows(Some(try_focus), LPARAM(0)) };
}

#[cfg(test)]
mod tests {
    use super::from_args;

    #[test]
    fn finds_the_action() {
        let wanted = Some("unix-popup".to_string());
        assert_eq!(from_args(&["app", "--action", "unix-popup"]), wanted);
        assert_eq!(from_args(&["app", "--action=unix-popup"]), wanted);
        assert_eq!(from_args(&["app", "-v", "--action", "unix-popup"]), wanted);
    }

    #[test]
    fn ignores_everything_else() {
        assert_eq!(from_args(&["app"]), None);
        assert_eq!(from_args(&["app", "unix-popup"]), None);
        assert_eq!(from_args(&["app", "--action"]), None);
        assert_eq!(from_args(&["app", "--action="]), None);
        assert_eq!(from_args(&["app", "--actions", "unix-popup"]), None);
    }
}
