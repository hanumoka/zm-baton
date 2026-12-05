//! 「완전히 종료」 (zm-docs DEC-0290 2).
//!
//! 1. Ask the core which programs run in the terminal besides the shell.
//! 2. If any, or if that cannot be found out, ask before going on. Otherwise go on.
//! 3. Close the window, ask the core to end the terminal and itself, and wait for it.
//! 4. If the core has not ended within five seconds, offer 「강제로 끝내기」. After a forced
//!    end, name the programs that still run.
//! 5. End the app, which removes the tray icon.
//!
//! A core that takes the connection but never answers is stuck: 「강제로 끝내기」 is offered
//! for it at once, since it could not answer step 1 either.
//!
//! Runs on its own thread: native dialogs block and must not run on the main thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use timo_ipc::{ConnectError, ProgramInfo, Programs};

use crate::core_client::{self, ReachError};
use crate::{procs, window};

static QUITTING: AtomicBool = AtomicBool::new(false);
const CORE_EXIT_WAIT: Duration = Duration::from_secs(5);

pub fn start(app: &AppHandle) {
    if QUITTING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        if run(&app) {
            app.exit(0);
        } else {
            QUITTING.store(false, Ordering::SeqCst);
        }
    });
}

/// Returns whether the app should end.
fn run(app: &AppHandle) -> bool {
    let mut core = match tauri::async_runtime::block_on(core_client::connect_running()) {
        Ok(core) => core,
        Err(ReachError::Connect(ConnectError::NotRunning)) => return true,
        Err(error) => return unreachable_core(app, error),
    };
    // Kept now, so a forced end later can check it is still this process.
    let core_process = procs::core_process(core.pid);

    let programs = tauri::async_runtime::block_on(core.programs());
    if let Some(text) = question(programs.as_ref().ok())
        && !confirm(app, &text, "종료")
    {
        return false;
    }

    window::close(app);
    let ended = core.shutdown(CORE_EXIT_WAIT, core_process.as_ref());
    if tauri::async_runtime::block_on(ended) {
        return true;
    }
    let Some(core_process) = core_process else {
        let text = "티모 코어가 5초 안에 끝나지 않았습니다.\n\
                    티모 창이 띄운 코어인지 확인하지 못해 강제로 끝낼 수 없습니다. \
                    트레이 아이콘은 남겨 둡니다.";
        inform(app, text);
        return false;
    };
    let text = "티모 코어가 5초 안에 끝나지 않았습니다.\n강제로 끝낼까요?";
    if !confirm(app, text, "강제로 끝내기") {
        return false;
    }
    force_end(app, &core_process)
}

/// The core could not be reached. A core that took the connection but does not answer is
/// stuck, and ending it is offered at once, as when it does not end in time (DEC-0290 2).
/// Otherwise only the window and the tray icon can be closed. Returns whether to end the app.
fn unreachable_core(app: &AppHandle, error: ReachError) -> bool {
    let reason = core_client::describe(&error);
    if let ReachError::NoAnswer {
        core_pid: Some(pid),
        ..
    } = error
        && let Some(core_process) = procs::core_process(pid)
    {
        let text = format!(
            "{reason}\n강제로 끝낼까요? 터미널에서 돌던 것도 함께 끝나고 되살릴 수 없습니다."
        );
        if !confirm(app, &text, "강제로 끝내기") {
            return false;
        }
        window::close(app);
        return force_end(app, &core_process);
    }
    let text = format!(
        "티모 코어에 붙지 못해, 터미널에서 실행 중인 프로그램이 있는지 알아내지 못했습니다.\n\
         {reason}\n\n창과 트레이 아이콘만 닫을까요? 코어는 끝내지 못합니다."
    );
    confirm(app, &text, "닫기")
}

/// Ends a stuck core and names the programs that still run a moment later.
/// Returns whether the app should end, which is always.
fn force_end(app: &AppHandle, core_process: &ProgramInfo) -> bool {
    // Read what runs under the core before ending it: a stuck core cannot say.
    let under_core = procs::under_core(core_process);
    procs::kill_core(core_process);
    let left = tauri::async_runtime::block_on(still_running_after(&under_core));
    if !left.is_empty() {
        let text = format!(
            "강제로 끝낸 뒤에도 다음 프로그램이 돌고 있습니다.\n{}",
            names(&left)
        );
        inform(app, &text);
    }
    true
}

/// Ending the core closes the terminal, and the programs in it usually end within a moment.
/// Waits up to two seconds for that, then returns those still running.
async fn still_running_after(programs: &[ProgramInfo]) -> Vec<ProgramInfo> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let left = procs::still_running(programs);
        if left.is_empty() || tokio::time::Instant::now() >= deadline {
            return left;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The question to ask before quitting, or None to quit without asking.
/// Unknown counts as running (DEC-0290 2-3).
fn question(programs: Option<&Programs>) -> Option<String> {
    match programs {
        Some(programs) if programs.known && programs.programs.is_empty() => None,
        Some(programs) if programs.known => Some(format!(
            "터미널에서 {}이(가) 실행 중입니다.\n종료하면 함께 끝나고 되살릴 수 없습니다.",
            names(&programs.programs)
        )),
        _ => Some(
            "터미널에서 실행 중인 프로그램이 있는지 알아내지 못했습니다.\n\
             종료하면 터미널에서 돌던 것이 모두 끝나고 되살릴 수 없습니다."
                .into(),
        ),
    }
}

/// Distinct program names in 「」, at most five, then how many more. Native dialogs show
/// text as is, so no Markdown.
fn names(programs: &[ProgramInfo]) -> String {
    let mut distinct: Vec<&str> = Vec::new();
    for program in programs {
        if !distinct.contains(&program.name.as_str()) {
            distinct.push(&program.name);
        }
    }
    let shown: Vec<String> = distinct
        .iter()
        .take(5)
        .map(|name| format!("「{name}」"))
        .collect();
    let mut text = shown.join(", ");
    if distinct.len() > 5 {
        text.push_str(&format!(" 외 {}개", distinct.len() - 5));
    }
    text
}

fn confirm(app: &AppHandle, text: &str, ok: &str) -> bool {
    app.dialog()
        .message(text)
        .title("티모")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            ok.into(),
            "취소".into(),
        ))
        .blocking_show()
}

fn inform(app: &AppHandle, text: &str) {
    app.dialog()
        .message(text)
        .title("티모")
        .kind(MessageDialogKind::Info)
        .blocking_show();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(name: &str) -> ProgramInfo {
        ProgramInfo {
            pid: 1,
            name: name.into(),
            start_time: 0,
        }
    }

    #[test]
    fn an_idle_terminal_quits_without_asking() {
        assert_eq!(
            question(Some(&Programs {
                known: true,
                programs: vec![]
            })),
            None
        );
    }

    #[test]
    fn a_running_program_is_named_in_the_question() {
        let programs = Programs {
            known: true,
            programs: vec![program("claude"), program("claude")],
        };
        let text = question(Some(&programs)).unwrap();
        assert!(text.contains("「claude」이(가) 실행 중입니다"), "{text}");
    }

    #[test]
    fn unknown_counts_as_running() {
        assert!(question(None).is_some());
        assert!(
            question(Some(&Programs {
                known: false,
                programs: vec![]
            }))
            .is_some()
        );
    }

    #[test]
    fn long_lists_are_cut_at_five_names() {
        let programs: Vec<ProgramInfo> = (0..7).map(|i| program(&format!("p{i}"))).collect();
        assert_eq!(
            names(&programs),
            "「p0」, 「p1」, 「p2」, 「p3」, 「p4」 외 2개"
        );
    }
}
