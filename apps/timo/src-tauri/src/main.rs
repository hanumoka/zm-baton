//! The Timo window (zm-docs DEC-0289): one terminal drawn by xterm.js, a tray icon, and the
//! core behind them.
//!
//! - Closing the window destroys it; the core and the tray icon stay.
//! - The tray's 「창 열기」 opens a new window, which attaches to the same terminal.
//! - The tray's 「완전히 종료」 ends the terminal, everything in it, the core and the app,
//!   always asking first (DEC-0290 2, DEC-0300).
//! - One window process for each Windows session: the single-instance plugin hands a second
//!   launch to the first, and the window process also holds a mutex of its own
//!   (`timo_ipc::claim_window`). Without it the process opens no window and no tray icon, says
//!   why and ends (round 11 of the PR #64 review, finding 141).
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
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use timo_ipc::ClaimError;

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
            // The plugins were set up before this: a second launch the plugin caught has ended.
            match timo_ipc::claim_window() {
                Ok(guard) => {
                    // Held until the app ends; `window::open` checks for it.
                    app.manage(guard);
                    tray::create(app.handle())?;
                    window::open(app.handle());
                }
                Err(why) => refuse(app.handle(), &why),
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("cannot start the Timo window");

    app.run(on_run_event);
}

/// This process is not the one window of this session: it opens nothing, says why, and ends.
fn refuse(app: &AppHandle, why: &ClaimError) {
    let text = refusal(why);
    let app = app.clone();
    // Native dialogs block and must not run on the main thread.
    std::thread::spawn(move || {
        app.dialog()
            .message(text)
            .title("티모")
            .kind(MessageDialogKind::Error)
            .blocking_show();
        app.exit(1);
    });
}

fn refusal(why: &ClaimError) -> String {
    match why {
        ClaimError::Taken => {
            "티모 창이 이 Windows 세션에서 이미 돌고 있어 하나 더 띄우지 않았습니다. \
                              트레이의 티모 아이콘에서 「창 열기」를 눌러 주세요."
                .into()
        }
        ClaimError::Failed(e) => format!(
            "이 Windows 세션에 티모 창이 하나뿐인지 확인하지 못해 띄우지 않았습니다. \
             창 둘이 한 터미널에 붙으면 한 창의 「완전히 종료」가 다른 창의 터미널까지 끝냅니다. ({e})"
        ),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether another window runs or whether that is not known, the process says so and does
    /// not become a second window (round 11, finding 141).
    #[test]
    fn a_window_process_that_is_not_the_only_one_says_why() {
        let taken = refusal(&ClaimError::Taken);
        assert!(taken.contains("이미 돌고 있어"), "{taken}");
        let failed = refusal(&ClaimError::Failed(std::io::Error::from_raw_os_error(5)));
        assert!(
            failed.contains("확인하지 못해 띄우지 않았습니다"),
            "{failed}"
        );
    }
}
