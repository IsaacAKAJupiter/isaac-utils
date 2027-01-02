//! Lets the frontend exchange things with other devices. `link::Command` and `link::Event` are what they exchange.
//! It runs as long as the app does, so that things arrive without the page being open.

use link::{Command, Link, Options};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Default)]
pub struct Devices(Mutex<Option<Link>>);

/// The frontend tries again if this fails, and shows why.
pub fn start(app: &AppHandle) {
    if let Err(e) = try_start(app) {
        eprintln!("Could not start exchanging things with other devices: {}", e);
    }
}

fn try_start(app: &AppHandle) -> Result<(), String> {
    let devices = app.state::<Devices>();
    let mut link = devices.0.lock().unwrap();
    if link.is_none() {
        let config = app.path().app_config_dir().map_err(|e| e.to_string())?;
        let to = app.clone();
        let downloads = app.path().download_dir().or_else(|_| app.path().home_dir()).map_err(|e| e.to_string())?;
        *link = Some(Link::new(Options::new(config.join("devices.json"), downloads), move |event| {
            let _ = to.emit_to("main", "e_link", event);
        })?);
    }
    Ok(())
}

/// The devices that are paired, which casting uses too.
#[cfg(any(windows, target_os = "linux"))]
pub fn store(app: &AppHandle) -> Result<std::sync::Arc<link::Store>, String> {
    try_start(app)?;
    let devices = app.state::<Devices>();
    let link = devices.0.lock().unwrap();
    Ok(link.as_ref().ok_or("Exchanging things with other devices isn't running.")?.store())
}

/// Gets it ready, unless it is already.
#[tauri::command]
pub fn c_link_start(app: AppHandle) -> Result<(), String> {
    try_start(&app)
}

#[tauri::command]
pub fn c_link_send(message: Command, devices: State<Devices>) -> Result<(), String> {
    match &*devices.0.lock().unwrap() {
        Some(link) => Ok(link.obey(message)),
        None => Err("Exchanging things with other devices isn't running.".to_string()),
    }
}
