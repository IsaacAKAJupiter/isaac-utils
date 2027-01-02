// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod cast;
mod get_selection;
mod link;
mod ws;

use arboard::Clipboard;
use dns_lookup::lookup_addr;
use futures::future::join_all;
use ipnet::Ipv4Net;
use serde_json::json;
use std::{
    fs::OpenOptions, io::{BufWriter, Write}, net::{IpAddr, Ipv4Addr, SocketAddr}, path::{Path, PathBuf}, str::FromStr, sync::Mutex
};
use tauri::{
    include_image,
    menu::{Menu, MenuBuilder, MenuItemBuilder, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, State, Wry,
};
use tauri_plugin_global_shortcut::Shortcut;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Result;

const TRAY_ID: &str = "main";

/// Starts the app without showing its window.
const HIDDEN_ARG: &str = "--hidden";

async fn scan_port(target: Ipv4Addr, port: u16, timeout: u64) -> (Ipv4Addr, bool) {
    let timeout = tokio::time::Duration::from_secs(timeout);
    let socket_address = SocketAddr::new(IpAddr::V4(target), port);

    let result = match tokio::time::timeout(timeout, TcpStream::connect(&socket_address)).await {
        Ok(Ok(_)) => true,
        _ => false,
    };

    return (target, result);
}

/// What the unix popup should show next. Kept until it asks, as it may still be loading.
#[derive(Default)]
struct UnixPopup(Mutex<Option<serde_json::Value>>);

#[tauri::command]
fn c_take_unix_popup(popup: State<UnixPopup>) -> Option<serde_json::Value> {
    popup.0.lock().unwrap().take()
}

#[tauri::command]
fn c_unix_to_readable(
    config: serde_json::Map<String, serde_json::Value>,
    popup: State<UnixPopup>,
    app: AppHandle,
) {
    // Get the selected content.
    let content = get_selection::get_text();

    // Handle the content from the clipboard.
    let parsed = content.trim().parse::<f64>();
    match parsed {
        Ok(f) => {
            // Show the unix popup window.
            *popup.0.lock().unwrap() = Some(json!({"number": f as i64, "config": config}));
            if let Some(window) = app.get_webview_window("unix_popup") {
                let _ = window.emit("e_unix_popup", ());
            }
        }
        Err(_) => {}
    };
}

#[tauri::command]
fn c_copy(value: String) -> bool {
    let clipboard = Clipboard::new();
    match clipboard {
        Ok(mut c) => c.set_text(value).is_ok(),
        Err(_) => false,
    }
}

#[tauri::command]
fn c_valid_shortcut(shortcut: String) -> bool {
    let result = Shortcut::try_from(shortcut.as_str());
    result.is_ok()
}

#[tauri::command]
async fn c_check_ports(size: usize, app: AppHandle) -> serde_json::Value {
    match netdev::get_default_interface() {
        Ok(interface) => {
            if interface.ipv4.is_empty() {
                return json!({"results": null});
            }

            println!("Default Interface:");
            println!("\tIPv4: {:?}", interface.ipv4);
            println!("\tIP: {:?}", interface.ipv4[0].addr());
            println!("\tSubnet Mask: {:?}", interface.ipv4[0].netmask());
            println!("\tPrefix Len: {:?}", interface.ipv4[0].prefix_len());

            match Ipv4Net::new(interface.ipv4[0].addr(), interface.ipv4[0].prefix_len()) {
                Ok(nw) => {
                    let hosts: Vec<_> = nw.hosts()
                        .filter(|host| *host != interface.ipv4[0].addr())
                        .collect();

                    let entry_count = hosts.len();
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.emit(
                            "e_p2p_scan",
                            json!({
                                "event": "count",
                                "data": entry_count,
                            }),
                        );
                    }

                    let chunks = hosts.chunks(size);
                    let mut results: Vec<serde_json::Value> = Vec::new();
                    for chunk in chunks {
                        let futures = chunk.iter().map(|&host| scan_port(host, 15446, 1));
                        let chunk_results = join_all(futures).await;

                        let mut filtered: Vec<_> = chunk_results
                            .into_iter()
                            .filter(|(_ip, success)| *success)
                            .map(|(ip, _success)| json!({ "ip": ip }))
                            .collect();

                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.emit(
                                "e_p2p_scan",
                                json!({
                                    "event": "processed",
                                    "data": chunk.len(),
                                }),
                            );
                        }
                        
                        results.append(&mut filtered);
                    }

                    return json!({ "results": results });
                }
                Err(e) => {
                    println!("NW Error: {}", e);
                }
            }
        }
        Err(e) => {
            println!("Error: {}", e);
        }
    }

    json!({"results": null})
}

#[tauri::command]
async fn c_get_hostname(ip: String) -> String {
    if let Ok(ipv4) = Ipv4Addr::from_str(ip.as_str()) {
        return match lookup_addr(&IpAddr::V4(ipv4)) {
            Ok(hostname) => hostname,
            Err(_) => "".to_string(),
        };
    }

    "".to_string()
}

#[tauri::command]
async fn c_save_file(path: String, name: String, data: Vec<u8>) -> bool {
    let final_filename = if name.is_empty() {
        String::new()
    } else {
        let sanitized = sanitize_filename::sanitize(&name);
        if sanitized.is_empty() {
            eprintln!("Error: Provided filename '{}' sanitized to an empty string.", name);
            return false;
        }
        sanitized
    };

    let full_path: PathBuf;
    if final_filename.is_empty() {
        full_path = PathBuf::from(&path);
    } else {
        full_path = Path::new(&path).join(&final_filename);
    }

    let file = match OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&full_path)
    {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Error opening file '{}': {}", full_path.display(), e);
            return false;
        }
    };

    let mut buf_writer = BufWriter::new(file);

    match buf_writer.write_all(&data) {
        Ok(_) => {
            match buf_writer.flush() {
                Ok(_) => {
                    println!("Successfully saved blob to: {}", full_path.display());
                    true
                }
                Err(e) => {
                    eprintln!("Error flushing data to file '{}': {}", full_path.display(), e);
                    false
                }
            }
        }
        Err(e) => {
            eprintln!("Error writing data to file '{}': {}", full_path.display(), e);
            false
        }
    }
}

fn make_tray_menu(
    app: &AppHandle,
    actions: &[actions::TrayAction],
) -> Result<Menu<Wry>, tauri::Error> {
    let show_hide = MenuItemBuilder::with_id("show_hide", "Show/Hide").build(app)?;
    let divider = PredefinedMenuItem::separator(app)?;
    let check_for_update =
        MenuItemBuilder::with_id("check_for_update", "Check for Update").build(app)?;
    let quit = MenuItemBuilder::with_id("quit", "Quit").build(app)?;

    let mut menu = MenuBuilder::new(app).items(&[&show_hide, &divider]);
    for action in actions {
        menu = menu.text(
            format!("{}{}", actions::MENU_PREFIX, action.id),
            &action.name,
        );
    }
    if !actions.is_empty() {
        menu = menu.separator();
    }
    menu.items(&[&check_for_update, &quit]).build()
}

/// The frontend sends the actions, as its tool registry has the list.
#[tauri::command]
fn c_set_tray_actions(actions: Vec<actions::TrayAction>, app: AppHandle) {
    let result = make_tray_menu(&app, &actions).and_then(|menu| match app.tray_by_id(TRAY_ID) {
        Some(tray) => tray.set_menu(Some(menu)),
        None => Ok(()),
    });
    if let Err(e) = result {
        eprintln!("Could not update the tray menu: {}", e);
    }
}

fn make_tray(app: &tauri::App) -> Result<(), tauri::Error> {
    let menu = make_tray_menu(app.handle(), &[])?;
    let _tray = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show_hide" => {
                if let Some(window) = app.get_webview_window("main") {
                    if window.is_visible().is_ok_and(|x| x) {
                        let _ = window.hide();
                    } else {
                        let _ = window.show();
                        let _ = window.center();
                    }
                }
            }
            "check_for_update" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.emit("e_check_for_update", json!({}));
                }
            }
            "quit" => {
                app.state::<cast::Cast>().quit();
                app.cleanup_before_exit();
                std::process::exit(0);
            }
            id => {
                if let Some(action) = id.strip_prefix(actions::MENU_PREFIX) {
                    #[cfg(windows)]
                    actions::focus_previous_app();
                    actions::request(app, action.to_string());
                }
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                show_main_window(app);
            }
        })
        .tooltip("Isaac Utils")
        .icon(include_image!("./icons/icon.png"))
        .build(app)?;

    Ok(())
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut context = tauri::generate_context!();

    // If started for an action or along with the computer, don't get in the way with the main window.
    let args: Vec<_> = std::env::args().collect();
    let action = actions::from_args(&args);
    if action.is_some() || args.iter().any(|arg| arg == HIDDEN_ARG) {
        for window in &mut context.config_mut().app.windows {
            window.visible = false;
        }
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![HIDDEN_ARG]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            match actions::from_args(&args) {
                Some(action) => actions::request(app, action),
                None => show_main_window(app),
            }
        }))
        .manage(actions::Pending::default())
        .manage(UnixPopup::default())
        .manage(cast::Cast::default())
        .manage(link::Devices::default())
        .invoke_handler(tauri::generate_handler![
            actions::c_take_actions,
            cast::c_cast_start,
            cast::c_cast_send,
            cast::c_cast_quit,
            cast::c_cast_should_resume,
            link::c_link_start,
            link::c_link_send,
            c_set_tray_actions,
            c_take_unix_popup,
            c_unix_to_readable,
            c_copy,
            c_valid_shortcut,
            c_check_ports,
            c_get_hostname,
            c_save_file,
        ])
        .setup(move |app| {
            let _ = make_tray(&app);
            link::start(app.handle());

            if let Some(action) = action {
                actions::request(app.handle(), action);
            }

            let handler_clone = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = ws::start(handler_clone.clone()).await {
                    eprintln!("Websocket server stopped with error: {}", e);
                    std::process::exit(1);
                } else {
                    println!("Websocket server stopped gracefully, closing.");
                    std::process::exit(2);
                }
            });

            // Uncomment below to automatically open devtools for the unix popup window.
            // #[cfg(debug_assertions)]
            // {
            //     if let Some(window) = app.get_webview_window("unix_popup") {
            //         window.open_devtools();
            //     }
            // }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::Focused(focused) => {
                // If not the main window and not focused, hide it.
                if window.label() == "unix_popup" && !focused {
                    let _ = window.hide();
                }
            }
            tauri::WindowEvent::CloseRequested { api, .. } => {
                // If the window is attempting to close, prevent and just hide.
                api.prevent_close();
                let _ = window.hide();
            }
            _ => {}
        })
        .build(context)
        .expect("error while running tauri application")
        .run(|_app_handle, event| match event {
            tauri::RunEvent::ExitRequested { api, .. } => api.prevent_exit(),
            _ => {}
        });
}
