//! Casts without the app, for testing. Takes a command of `Command` as JSON on every line, and prints every event.
//! Usage: cargo run --example console -- <settings file> <file with the paired devices>

#[cfg(any(windows, target_os = "linux"))]
fn main() {
    // The app has this too. Without it, Windows lies about the size of monitors.
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::*;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let path = std::env::args().nth(1).expect("the settings file is missing");
    let devices = std::env::args().nth(2).expect("the file with the paired devices is missing");
    let devices = std::sync::Arc::new(link::Store::open(devices.as_ref()).unwrap());
    let show = |event| println!("{}", serde_json::to_string(&event).unwrap());
    let caster = cast::Caster::new(path.as_ref(), devices, show).unwrap();
    for line in std::io::stdin().lines() {
        match serde_json::from_str(&line.unwrap()) {
            Ok(command) => caster.obey(command),
            Err(e) => eprintln!("not a command: {e}"),
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() {}
