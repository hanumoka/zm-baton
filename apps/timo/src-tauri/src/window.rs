//! The one window (zm-docs DEC-0289 3: no tabs, no second window).

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::quit;

pub const MAIN: &str = "main";

/// Brings the window forward, creating it if it was closed. Does nothing while the app
/// quits: the quit flow has closed the window or is about to. Does nothing either in a
/// process that is not the one window of this session (`timo_ipc::claim_window`): the
/// single-instance plugin may still hand it a later launch.
pub fn open(app: &AppHandle) {
    if quit::is_quitting() || app.try_state::<timo_ipc::WindowGuard>().is_none() {
        return;
    }
    if let Some(window) = app.get_webview_window(MAIN) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let built = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
        .title("티모")
        .inner_size(1000.0, 640.0)
        .min_inner_size(480.0, 300.0)
        .build();
    match built {
        Ok(window) => {
            let _ = window.set_focus();
        }
        Err(e) => eprintln!("timo: cannot open the window: {e}"),
    }
}

/// Destroys the window if it is open. The terminal keeps running in the core.
pub fn close(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN) {
        let _ = window.destroy();
    }
}
