//! Casts without the app, for testing. Takes a command of `Command` as JSON on every line, and prints every event.
//! Usage: cargo run --example console -- <settings file>

#[cfg(any(windows, target_os = "linux"))]
fn main() {
    // The app has this too. Without it, Windows lies about the size of monitors.
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::*;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let path = std::env::args().nth(1).expect("the settings file is missing");
    let show = |event| println!("{}", serde_json::to_string(&event).unwrap());
    let caster = cast::Caster::new(path.as_ref(), show).unwrap();
    for line in std::io::stdin().lines() {
        match serde_json::from_str(&line.unwrap()) {
            Ok(command) => caster.obey(command),
            Err(e) => eprintln!("not a command: {e}"),
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() {}
