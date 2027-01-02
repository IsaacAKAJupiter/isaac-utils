//! Helps to tell the monitors apart: small pictures of them, and their numbers shown on them.

use std::collections::BTreeMap;
use std::sync::Once;
use std::time::{Duration, Instant};

use base64::{Engine, prelude::BASE64_STANDARD};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, HSTRING, PCWSTR, Result, w};

use crate::caster::Monitor;

/// The main one comes first.
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn see(monitor: HMONITOR, _: HDC, _: *mut RECT, seen: LPARAM) -> BOOL {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        unsafe {
            if GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
                let area = info.monitorInfo.rcMonitor;
                let name = String::from_utf16_lossy(&info.szDevice);
                let name = name.trim_end_matches('\0');
                (*(seen.0 as *mut Vec<Monitor>)).push(Monitor {
                    name: name.into(),
                    number: name.trim_start_matches(r"\\.\DISPLAY").parse().unwrap_or_default(),
                    main: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                    left: area.left,
                    top: area.top,
                    width: area.right - area.left,
                    height: area.bottom - area.top,
                });
            }
        }
        true.into()
    }
    let mut all = Vec::new();
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(see), LPARAM(&raw mut all as isize)) };
    all.sort_by_key(|m: &Monitor| (!m.main, m.number));
    all
}

/// Returns PNG data URLs by the monitor's name. Ones that can't be captured right now are left out.
pub fn thumbnails() -> BTreeMap<String, String> {
    let picture = |m: Monitor| match thumbnail(&m, 320) {
        Ok(png) => Some((m.name, format!("data:image/png;base64,{}", BASE64_STANDARD.encode(png)))),
        Err(e) => {
            eprintln!("cast: no picture of {}: {e}", m.name);
            None
        }
    };
    monitors().into_iter().filter_map(picture).collect()
}

fn thumbnail(monitor: &Monitor, long_side: i32) -> Result<Vec<u8>> {
    let long = monitor.width.max(monitor.height).max(1);
    let width = (monitor.width * long_side / long).max(1);
    let height = (monitor.height * long_side / long).max(1);
    let rgb = capture(monitor, width, height)?;
    let mut file = Vec::new();
    let mut png = png::Encoder::new(&mut file, width as u32, height as u32);
    png.set_color(png::ColorType::Rgb);
    png.set_compression(png::Compression::Fast);
    let written = png.write_header().and_then(|mut image| image.write_image_data(&rgb));
    written.map_err(|e| Error::new(E_FAIL, e.to_string()))?;
    Ok(file)
}

/// A full picture of a monitor, as red, green and blue for each pixel.
pub struct ScreenPicture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Takes a picture of the monitor at that point, or of the main one if there is none.
pub fn picture_at(x: i32, y: i32) -> std::result::Result<ScreenPicture, String> {
    let all = monitors();
    let monitor = monitor_at(&all, x, y).ok_or("There is no monitor.")?;
    let rgb = capture(monitor, monitor.width, monitor.height).map_err(|e| e.to_string())?;
    Ok(ScreenPicture { width: monitor.width as u32, height: monitor.height as u32, rgb })
}

fn monitor_at(all: &[Monitor], x: i32, y: i32) -> Option<&Monitor> {
    let within = |m: &&Monitor| (m.left..m.left + m.width).contains(&x) && (m.top..m.top + m.height).contains(&y);
    all.iter().find(within).or(all.first())
}

/// Uses GDI, which works next to a cast. Capturing a second time the way `Screen` does may not.
fn capture(monitor: &Monitor, width: i32, height: i32) -> Result<Vec<u8>> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // Negative for top to bottom.
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut rgb = Vec::new();
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let mut pixels = std::ptr::null_mut();
        let copied = CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut pixels, None, 0).and_then(|bitmap| {
            let old = SelectObject(memory, bitmap.into());
            SetStretchBltMode(memory, HALFTONE);
            let (left, top) = (monitor.left, monitor.top);
            let copied = StretchBlt(
                memory,
                0,
                0,
                width,
                height,
                Some(screen),
                left,
                top,
                monitor.width,
                monitor.height,
                SRCCOPY,
            );
            let copied = if copied.as_bool() { Ok(()) } else { Err(Error::from_thread()) };
            if copied.is_ok() {
                let bgrx = std::slice::from_raw_parts(pixels.cast::<u8>(), (width * height * 4) as usize);
                rgb = bgrx.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
            }
            SelectObject(memory, old);
            let _ = DeleteObject(bitmap.into());
            copied
        });
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        copied?;
    }
    Ok(rgb)
}

const CLASS: PCWSTR = w!("isaac-utils-monitor-number");

/// Shows each monitor's number on it for a while.
pub fn identify(how_long: Duration) {
    static REGISTERED: Once = Once::new();
    unsafe {
        REGISTERED.call_once(|| {
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(paint_number),
                hbrBackground: CreateSolidBrush(COLORREF(0x0d75cc)),
                lpszClassName: CLASS,
                ..Default::default()
            });
        });
        let show = |m: Monitor| {
            let side = m.width.min(m.height) / 3;
            let (left, top) = (m.left + (m.width - side) / 2, m.top + (m.height - side) / 2);
            let number = HSTRING::from(m.number.to_string());
            let on_top = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let style = WS_POPUP | WS_VISIBLE;
            CreateWindowExW(on_top, CLASS, &number, style, left, top, side, side, None, None, None, None).ok()
        };
        let windows: Vec<_> = monitors().into_iter().filter_map(show).collect();
        let since = Instant::now();
        while since.elapsed() < how_long {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        for window in windows {
            let _ = DestroyWindow(window);
        }
    }
}

unsafe extern "system" fn paint_number(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if message != WM_PAINT {
            return DefWindowProcW(window, message, w, l);
        }
        let mut job = PAINTSTRUCT::default();
        let dc = BeginPaint(window, &mut job);
        let mut area = RECT::default();
        let _ = GetClientRect(window, &mut area);
        let mut text = [0; 8];
        let length = GetWindowTextW(window, &mut text) as usize;
        let font = CreateFontIndirectW(&LOGFONTW {
            lfHeight: area.bottom * 3 / 4,
            lfWeight: 500,
            lfFaceName: std::array::from_fn(|i| *b"Segoe UI".get(i).unwrap_or(&0) as u16),
            ..Default::default()
        });
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0xFFFFFF));
        DrawTextW(dc, &mut text[..length], &mut area, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
        let _ = EndPaint(window, &job);
        LRESULT(0)
    }
}

#[test]
fn finds_the_monitor_at_a_point() {
    let monitor = |number, left| Monitor {
        name: String::new(),
        number,
        main: number == 1,
        left,
        top: 0,
        width: 100,
        height: 50,
    };
    let all = [monitor(1, 0), monitor(2, -100)];
    let number_at = |x, y| monitor_at(&all, x, y).unwrap().number;
    assert_eq!(number_at(0, 0), 1);
    assert_eq!(number_at(-1, 49), 2);
    assert_eq!(number_at(500, 500), 1);
    assert!(monitor_at(&[], 0, 0).is_none());
}

#[test]
fn takes_a_full_picture() {
    let main = &monitors()[0];
    let picture = picture_at(main.left, main.top).unwrap();
    assert_eq!((picture.width as i32, picture.height as i32), (main.width, main.height));
    assert_eq!(picture.rgb.len(), (main.width * main.height * 3) as usize);
}

#[test]
fn takes_pictures_of_every_monitor() {
    let monitors = monitors();
    assert!(monitors[0].main && monitors.iter().filter(|m| m.main).count() == 1);
    let images = thumbnails();
    for m in &monitors {
        let png = images[&m.name].strip_prefix("data:image/png;base64,").unwrap();
        let png = BASE64_STANDARD.decode(png).unwrap();
        let image = png::Decoder::new(std::io::Cursor::new(&png)).read_info().unwrap();
        let (width, height) = image.info().size();
        assert_eq!(width.max(height), 320);
        assert_eq!(width > height, m.width > m.height);
        println!("{m:?}, {} bytes", png.len());
    }
}
