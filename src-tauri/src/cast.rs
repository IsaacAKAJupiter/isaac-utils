//! Lets the frontend control casting, which runs in this app. `cast::Command` and `cast::Event` are what they exchange.

#[cfg(any(windows, target_os = "linux"))]
pub use here::*;
#[cfg(not(any(windows, target_os = "linux")))]
pub use elsewhere::*;

#[cfg(any(windows, target_os = "linux"))]
mod here {
    use cast::{Caster, Command};
    use serde_json::Value;
    use std::{path::PathBuf, sync::Mutex};
    use tauri::{AppHandle, Emitter, Manager, State};

    #[derive(Default)]
    pub struct Cast(Mutex<Option<Caster>>);

    impl Cast {
        /// Ends casting after telling the receiver.
        pub fn quit(&self) {
            drop(self.0.lock().unwrap().take());
        }
    }

    /// The same file as the separate app, Isaac's Simple Screencast, so that receivers stay paired.
    fn settings(app: &AppHandle) -> Result<PathBuf, String> {
        let config = app.path().config_dir().map_err(|e| e.to_string())?;
        Ok(config.join("isaacs-simple-screencast/settings.json"))
    }

    /// Gets casting ready, unless it is already.
    #[tauri::command]
    pub fn c_cast_start(cast: State<Cast>, app: AppHandle) -> Result<(), String> {
        let mut caster = cast.0.lock().unwrap();
        if caster.is_none() {
            let to = app.clone();
            *caster = Some(Caster::new(&settings(&app)?, move |event| {
                let _ = to.emit_to("main", "e_cast", event);
            })?);
        }
        Ok(())
    }

    #[tauri::command]
    pub fn c_cast_send(message: Command, cast: State<Cast>) -> Result<(), String> {
        match &*cast.0.lock().unwrap() {
            Some(caster) => Ok(caster.obey(message)),
            None => Err("Casting isn't running.".to_string()),
        }
    }

    #[tauri::command]
    pub async fn c_cast_quit(app: AppHandle) -> Result<(), String> {
        tokio::task::spawn_blocking(move || app.state::<Cast>().quit())
            .await
            .map_err(|e| e.to_string())
    }

    /// Whether sound was being cast when the app last closed, which should then carry on.
    #[tauri::command]
    pub fn c_cast_should_resume(app: AppHandle) -> bool {
        settings(&app)
            .and_then(|path| std::fs::read(path).map_err(|e| e.to_string()))
            .is_ok_and(|settings| sound_was_on(&settings))
    }

    fn sound_was_on(settings: &[u8]) -> bool {
        serde_json::from_slice::<Value>(settings)
            .ok()
            .and_then(|settings| settings["soundOn"].as_str().map(|id| !id.is_empty()))
            .unwrap_or(false)
    }

    #[test]
    fn knows_when_to_resume() {
        assert!(sound_was_on(br#"{"soundOn":"abc"}"#));
        assert!(!sound_was_on(br#"{"soundOn":""}"#));
        assert!(!sound_was_on(b"{}"));
        assert!(!sound_was_on(b"broken"));
    }
}

/// The Cast page isn't there on other systems.
#[cfg(not(any(windows, target_os = "linux")))]
mod elsewhere {
    use serde_json::Value;

    const PROBLEM: &str = "Casting only works on Windows and Linux.";

    #[derive(Default)]
    pub struct Cast;

    impl Cast {
        pub fn quit(&self) {}
    }

    #[tauri::command]
    pub fn c_cast_start() -> Result<(), String> {
        Err(PROBLEM.to_string())
    }

    #[tauri::command]
    pub fn c_cast_send(message: Value) -> Result<(), String> {
        let _ = message;
        Err(PROBLEM.to_string())
    }

    #[tauri::command]
    pub fn c_cast_quit() {}

    #[tauri::command]
    pub fn c_cast_should_resume() -> bool {
        false
    }
}
