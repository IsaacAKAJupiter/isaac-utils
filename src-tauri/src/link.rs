//! Lets the frontend exchange things with other devices. `link::Command` and `link::Event` are what they exchange.
//! It runs as long as the app does, so that things arrive without the page being open.

use link::{Command, Link, Options};
use std::sync::Mutex;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Default)]
pub struct Devices(Mutex<Option<Link>>);

/// Keeps the last picture on the clipboard, as on Linux that needs the app that put it there.
#[derive(Default)]
pub struct PictureClipboard(Mutex<Option<arboard::Clipboard>>);

fn copy_picture(app: &AppHandle, path: &Path) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| format!("The picture could not be read: {}", e))?;
    let picture = image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg)
        .map_err(|e| format!("The picture could not be read: {}", e))?
        .into_rgba8();
    put_on_clipboard(app, picture, false)
}

/// A private picture stays out of the clipboard history, which may save or sync it.
pub fn put_on_clipboard(app: &AppHandle, picture: image::RgbaImage, private: bool) -> Result<(), String> {
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let bytes = picture.into_raw().into();
    let state = app.state::<PictureClipboard>();
    let mut clipboard = state.0.lock().unwrap();
    if clipboard.is_none() {
        *clipboard = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    #[allow(unused_mut)]
    let mut set = clipboard.as_mut().unwrap().set();
    if private {
        #[cfg(windows)]
        {
            use arboard::SetExtWindows;
            set = set.exclude_from_cloud().exclude_from_history();
        }
        #[cfg(target_os = "linux")]
        {
            use arboard::SetExtLinux;
            set = set.exclude_from_history();
        }
    }
    let result = set.image(arboard::ImageData { width, height, bytes });
    result.map_err(|e| {
        // The connection to the desktop may be gone, so start over next time.
        *clipboard = None;
        e.to_string()
    })
}

/// A picture that was just received, if that's what the event is about.
fn new_picture(event: &link::Event) -> Option<(String, PathBuf)> {
    match event {
        link::Event::Item { item } if item.incoming && item.status == link::Status::Done => match &item.content {
            link::Content::Files { picture: true, saved: Some(path), .. } => Some((item.name.clone(), path.clone())),
            _ => None,
        },
        _ => None,
    }
}

/// Puts a received picture on the clipboard again.
#[tauri::command(async)]
pub fn c_copy_picture(path: PathBuf, app: AppHandle) -> Result<(), String> {
    copy_picture(&app, &path)
}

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
        let pictures = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("pictures");
        *link = Some(Link::new(Options::new(config.join("devices.json"), downloads, pictures), move |event| {
            let picture = new_picture(&event);
            let _ = to.emit_to("main", "e_link", event);
            if let Some((name, path)) = picture {
                let app = to.clone();
                // Not here, as nothing else arrives until this is done.
                std::thread::spawn(move || {
                    let problem = copy_picture(&app, &path).err();
                    if let Some(e) = &problem {
                        eprintln!("Could not copy the picture: {}", e);
                    }
                    let _ = app.emit_to("main", "e_picture", serde_json::json!({ "name": name, "problem": problem }));
                });
            }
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
