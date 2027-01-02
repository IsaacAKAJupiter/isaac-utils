//! Takes a picture of the screen to search with Google Lens. The user crops it, and pastes it into Google's page.
//! The app itself never sends it. It's only kept in memory, and goes once the window for cropping closes.

use image::{imageops, RgbImage};
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{ipc::Response, AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

pub const WINDOW: &str = "lens";

/// Google's page with the box for a picture already open. It takes a pasted one.
const GOOGLE_LENS: &str = "https://www.google.com/?olud";

/// Google takes files of up to 20 MB, which a picture of this many pixels always fits in.
const MOST_PIXELS: u32 = 6_000_000;

#[derive(Default)]
pub struct Lens {
    picture: Mutex<Option<RgbImage>>,
    /// A picture is being taken, which may be waiting for the user's permission.
    busy: AtomicBool,
}

/// The part to keep. Everything is from 0 to 1 across the picture.
#[derive(Deserialize)]
pub struct Area {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

/// Takes a picture and opens the window for cropping it.
#[tauri::command]
pub async fn c_lens_start(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }
    let lens = app.state::<Lens>();
    if lens.busy.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let result = start(&app, &lens).await;
    lens.busy.store(false, Ordering::SeqCst);
    result
}

async fn start(app: &AppHandle, lens: &Lens) -> Result<(), String> {
    let picture = take_picture(app).await?;
    *lens.picture.lock().unwrap() = Some(picture);
    // The page shows it once the picture is there.
    let window = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::default())
        .title("Search with Google Lens")
        .inner_size(1000.0, 700.0)
        .min_inner_size(600.0, 400.0)
        .center()
        .visible(false)
        .build();
    if let Err(e) = window {
        forget(app);
        return Err(e.to_string());
    }
    Ok(())
}

/// Returns the picture as a JPEG, only to show it.
#[tauri::command(async)]
pub fn c_lens_picture(lens: State<Lens>) -> Result<Response, String> {
    let picture = lens.picture.lock().unwrap();
    let picture = picture.as_ref().ok_or("The picture is gone. Take a new one.")?;
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85)
        .encode_image(picture)
        .map_err(|e| e.to_string())?;
    Ok(Response::new(jpeg))
}

/// Copies the picture, or a part of it, and opens Google's page.
#[tauri::command(async)]
pub fn c_lens_finish(area: Option<Area>, lens: State<Lens>, app: AppHandle) -> Result<(), String> {
    let picture = {
        let picture = lens.picture.lock().unwrap();
        prepare(picture.as_ref().ok_or("The picture is gone. Take a new one.")?, area.as_ref())
    };
    let picture = image::DynamicImage::from(picture).into_rgba8();
    crate::link::put_on_clipboard(&app, picture, true).map_err(|e| format!("Could not copy the picture: {}", e))?;
    app.opener()
        .open_url(GOOGLE_LENS, None::<&str>)
        .map_err(|e| format!("The picture is copied, but {} could not be opened: {}", GOOGLE_LENS, e))?;
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.destroy();
    }
    Ok(())
}

pub fn forget(app: &AppHandle) {
    *app.state::<Lens>().picture.lock().unwrap() = None;
}

/// Crops it, and makes it smaller if it's too big for Google.
fn prepare(picture: &RgbImage, area: Option<&Area>) -> RgbImage {
    let (width, height) = picture.dimensions();
    let (left, width) = area.map_or((0, width), |a| part(a.left, a.width, width));
    let (top, height) = area.map_or((0, height), |a| part(a.top, a.height, height));
    let cropped = imageops::crop_imm(picture, left, top, width, height).to_image();
    let pixels = width as f64 * height as f64;
    if pixels <= MOST_PIXELS as f64 {
        return cropped;
    }
    let scale = (MOST_PIXELS as f64 / pixels).sqrt();
    let smaller = |side: u32| ((side as f64 * scale) as u32).max(1);
    imageops::thumbnail(&cropped, smaller(width), smaller(height))
}

/// Returns the first pixel and how many, which is at least one and never outside of the picture.
fn part(start: f64, length: f64, total: u32) -> (u32, u32) {
    let pixel = |at: f64| (at.clamp(0.0, 1.0) * total as f64).round() as u32;
    let first = pixel(start).min(total.saturating_sub(1));
    (first, pixel(start + length).saturating_sub(first).max(1))
}

/// The monitor that the mouse is on.
#[cfg(windows)]
async fn take_picture(app: &AppHandle) -> Result<RgbImage, String> {
    let mouse = app.cursor_position().map_err(|e| e.to_string())?;
    // The tray menu takes a moment to fade away.
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    let picture = cast::picture_at(mouse.x as i32, mouse.y as i32)?;
    RgbImage::from_raw(picture.width, picture.height, picture.rgb).ok_or("The picture is incomplete.".into())
}

/// Every monitor together. The desktop asks the user for permission, mostly only the first time.
#[cfg(target_os = "linux")]
async fn take_picture(_: &AppHandle) -> Result<RgbImage, String> {
    use ashpd::desktop::screenshot::Screenshot;

    let asking = async { Screenshot::request().interactive(false).send().await?.response() };
    let answer = asking.await.map_err(|e| {
        format!("The desktop didn't allow it. If you said no before, change that in its privacy settings. ({})", e)
    })?;
    let path = tauri::Url::parse(answer.uri().as_str())
        .ok()
        .and_then(|url| url.to_file_path().ok())
        .ok_or("The desktop didn't say where the picture is.")?;
    let data = take_file(&path)?;
    Ok(image::load_from_memory(&data).map_err(|e| e.to_string())?.into_rgb8())
}

#[cfg(not(any(windows, target_os = "linux")))]
async fn take_picture(_: &AppHandle) -> Result<RgbImage, String> {
    Err("This only works on Windows and Linux.".into())
}

/// Reads the file and deletes it, as the desktop saves the picture in the user's folder and leaves it there.
#[cfg(any(target_os = "linux", test))]
fn take_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let data = std::fs::read(path);
    std::fs::remove_file(path)
        .map_err(|e| format!("The picture in {} could not be deleted, so delete it yourself. ({})", path.display(), e))?;
    data.map_err(|e| format!("The picture could not be read: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each pixel says where it is.
    fn picture(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| image::Rgb([x as u8, y as u8, 0]))
    }

    #[test]
    fn crops() {
        let area = Area { left: 0.5, top: 0.25, width: 0.25, height: 0.5 };
        let cropped = prepare(&picture(100, 80), Some(&area));
        assert_eq!(cropped.dimensions(), (25, 40));
        assert_eq!(cropped.get_pixel(0, 0).0, [50, 20, 0]);
        assert_eq!(cropped.get_pixel(24, 39).0, [74, 59, 0]);
    }

    #[test]
    fn keeps_all_of_it_without_an_area() {
        assert_eq!(prepare(&picture(100, 80), None), picture(100, 80));
    }

    #[test]
    fn stays_inside_the_picture() {
        assert_eq!(part(0.0, 1.0, 100), (0, 100));
        assert_eq!(part(-1.0, 1.5, 100), (0, 50));
        assert_eq!(part(0.9, 5.0, 100), (90, 10));
        assert_eq!(part(1.0, 0.0, 100), (99, 1));
        assert_eq!(part(f64::NAN, f64::NAN, 100), (0, 1));
    }

    #[test]
    fn makes_big_ones_smaller() {
        let (width, height) = prepare(&RgbImage::new(8000, 2000), None).dimensions();
        assert!(width * height <= MOST_PIXELS && width * height > MOST_PIXELS * 9 / 10);
        assert_eq!(width / height, 4);
    }

    #[test]
    fn takes_only_that_file() {
        let folder = std::env::temp_dir().join(format!("isaac-utils-lens-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (wanted, other) = (folder.join("Screenshot 1.png"), folder.join("Screenshot 2.png"));
        std::fs::write(&wanted, "picture").unwrap();
        std::fs::write(&other, "other").unwrap();
        assert_eq!(take_file(&wanted).unwrap(), b"picture");
        assert!(!wanted.exists() && other.exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
