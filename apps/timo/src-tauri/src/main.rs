//! The Timo window (zm-docs DEC-0289): one terminal drawn by xterm.js, a tray icon, and the
//! core behind them.
//!
//! - Closing the window destroys it; the core and the tray icon stay.
//! - The tray's 「창 열기」 opens a new window, which attaches to the same terminal.
//! - The tray's 「완전히 종료」 ends the terminal, everything in it, the core and the app,
//!   always asking first (DEC-0290 2, DEC-0300).
//!
//! Timo's first goal is Windows only (zm-docs DEC-0299): macOS, with its menu bar, Cmd+Q
//! and Dock icon, comes with the port in the second goal.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("Timo's first goal is Windows only (zm-docs DEC-0299); macOS comes second.");

mod commands;
mod core_client;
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
            window::open(app.handle());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("cannot start the Timo window");

    app.run(on_run_event);
}

fn on_run_event(_app: &AppHandle, event: RunEvent) {
    // The last window closed: stay in the tray. Only the quit flow's `exit` ends the app.
    if let RunEvent::ExitRequested {
        code: None, api, ..
    } = event
    {
        api.prevent_exit();
    }
}
