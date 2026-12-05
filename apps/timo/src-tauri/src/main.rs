//! The Timo window (zm-docs DEC-0289): one terminal drawn by xterm.js, a tray icon, and the
//! core behind them.
//!
//! - Closing the window destroys it; the core and the tray icon stay.
//! - The tray's 「창 열기」 opens a new window, which attaches to the same terminal.
//! - The tray's 「완전히 종료」 (and Cmd+Q on macOS) ends the terminal, the core and the
//!   app, asking first if a program is running in the terminal (DEC-0290 2).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod core_client;
mod menu;
mod procs;
mod quit;
mod tray;
mod window;

use tauri::{AppHandle, Manager, RunEvent, WindowEvent};

fn main() {
    let app = tauri::Builder::default()
        // First plugin: a second launch only brings the existing window forward.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            window::open(app)
        }))
        .plugin(tauri_plugin_dialog::init())
        .manage(commands::Session::default())
        .invoke_handler(tauri::generate_handler![
            commands::attach,
            commands::send_input,
            commands::resize,
            commands::restart_shell
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::Destroyed = event {
                window.state::<commands::Session>().stop();
            }
        })
        .setup(|app| {
            tray::create(app.handle())?;
            if cfg!(target_os = "macos") {
                menu::install(app.handle())?;
            }
            window::open(app.handle());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("cannot start the Timo window");

    app.run(on_run_event);
}

// `app` is used only on macOS.
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
fn on_run_event(app: &AppHandle, event: RunEvent) {
    match event {
        // The last window closed: stay in the tray. Only the quit flow's `exit` ends the app.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        // macOS: a click on the Dock icon with no window open opens the window.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => window::open(app),
        _ => {}
    }
}
