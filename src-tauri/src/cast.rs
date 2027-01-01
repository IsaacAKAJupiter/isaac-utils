//! Runs the program that casts, and passes JSON messages between it and the frontend.
//! It's the Windows app of isaacs-simple-screencast, whose `sidecar.go` describes the messages.

use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_shell::{
    process::{CommandChild, CommandEvent},
    ShellExt,
};

const PROGRAM: &str = "isaacs-simple-screencast";

#[derive(Default)]
pub struct Cast {
    child: Mutex<Option<CommandChild>>,
    running: AtomicBool,
}

/// Starts the program, unless it's running already.
#[tauri::command]
pub fn c_cast_start(cast: State<Cast>, app: AppHandle) -> Result<(), String> {
    let mut child = cast.child.lock().unwrap();
    if cast.running.load(Ordering::SeqCst) {
        return Ok(());
    }

    let (mut events, started) = app
        .shell()
        .sidecar(PROGRAM)
        .and_then(|command| command.arg("-sidecar").spawn())
        .map_err(|e| e.to_string())?;
    *child = Some(started);
    cast.running.store(true, Ordering::SeqCst);

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(event) = events.recv().await {
            match event {
                CommandEvent::Stdout(line) => match serde_json::from_slice::<Value>(&line) {
                    Ok(message) => {
                        let _ = app.emit_to("main", "e_cast", message);
                    }
                    Err(e) => eprintln!("Unexpected output from {}: {}", PROGRAM, e),
                },
                CommandEvent::Stderr(line) => {
                    eprint!("{}: {}", PROGRAM, String::from_utf8_lossy(&line))
                }
                CommandEvent::Terminated(_) => break,
                _ => {}
            }
        }

        let cast = app.state::<Cast>();
        *cast.child.lock().unwrap() = None;
        cast.running.store(false, Ordering::SeqCst);
        let _ = app.emit_to("main", "e_cast", json!({ "event": "ended" }));
    });

    Ok(())
}

#[tauri::command]
pub fn c_cast_send(message: Value, cast: State<Cast>) -> Result<(), String> {
    match cast.child.lock().unwrap().as_mut() {
        Some(child) => child
            .write(format!("{}\n", message).as_bytes())
            .map_err(|e| e.to_string()),
        None => Err("Casting isn't running.".to_string()),
    }
}

/// Ends the program and waits for it, as an update can't replace it while it runs.
#[tauri::command]
pub async fn c_cast_quit(cast: State<'_, Cast>) -> Result<(), String> {
    // It quits by itself once its input closes, after telling the receiver.
    drop(cast.child.lock().unwrap().take());
    for _ in 0..50 {
        if !cast.running.load(Ordering::SeqCst) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    Err("Casting didn't stop in time.".to_string())
}

/// Whether sound was being cast when the app last closed, which should then carry on.
#[tauri::command]
pub fn c_cast_should_resume(app: AppHandle) -> bool {
    if !cfg!(windows) {
        return false;
    }

    app.path()
        .config_dir()
        .ok()
        .and_then(|dir| std::fs::read(dir.join(PROGRAM).join("settings.json")).ok())
        .is_some_and(|settings| sound_was_on(&settings))
}

fn sound_was_on(settings: &[u8]) -> bool {
    serde_json::from_slice::<Value>(settings)
        .ok()
        .and_then(|settings| settings["soundOn"].as_str().map(|id| !id.is_empty()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::sound_was_on;

    #[test]
    fn knows_when_to_resume() {
        assert!(sound_was_on(br#"{"soundOn":"abc"}"#));
        assert!(!sound_was_on(br#"{"soundOn":""}"#));
        assert!(!sound_was_on(b"{}"));
        assert!(!sound_was_on(b"broken"));
    }
}
