//! 「완전히 종료」 (zm-docs DEC-0290 2).
//!
//! 1. Wait for a core that is being started, and start none until this flow ends.
//! 2. Ask the core which programs run in the terminal besides the shell. If any, or if that
//!    cannot be found out, ask before going on.
//! 3. Read the processes under the core, close the window, ask the core to end the terminal
//!    and itself, and wait for its process to end.
//! 4. If it has not ended within five seconds, offer 「강제로 끝내기」, only for a core this
//!    window started (see `core_client`).
//! 5. Name what still runs: the core, and the processes read in step 3 or listed by the core.
//!    A process the OS does not describe is named as not checked, never as ended.
//! 6. End the app, which removes the tray icon.
//!
//! A core that takes the connection but never answers is stuck: 「강제로 끝내기」 is offered
//! for it at once, since it could not answer step 2 either. So is a core this window started
//! that never opened the channel.
//!
//! Runs on its own thread: native dialogs block and must not run on the main thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::AppHandle;
use tauri::async_runtime::block_on;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use timo_ipc::{ConnectError, ProgramInfo, Programs};

use crate::core_client::{self, Core, OwnCore, ReachError};
use crate::procs::{self, Left};
use crate::window;

static QUITTING: AtomicBool = AtomicBool::new(false);
const CORE_EXIT_WAIT: Duration = Duration::from_secs(5);

/// Whether the quit flow runs. While it does, no window opens and no core starts.
pub fn is_quitting() -> bool {
    QUITTING.load(Ordering::SeqCst)
}

pub fn start(app: &AppHandle) {
    if QUITTING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let no_start = core_client::STARTING.blocking_lock();
        let end = run(&app);
        if !end {
            // Before a start waiting for the lock can see the flag.
            QUITTING.store(false, Ordering::SeqCst);
        }
        drop(no_start);
        if end {
            app.exit(0);
        }
    });
}

/// Returns whether the app should end.
fn run(app: &AppHandle) -> bool {
    let mut core = match block_on(core_client::connect_running()) {
        Ok(core) => core,
        Err(ReachError::Connect(ConnectError::NotRunning)) => {
            return match core_client::started_core() {
                Some(core) => stuck(app, "티모 창이 띄운 코어가 통로를 열지 않았습니다.", &core),
                None => true,
            };
        }
        Err(error) => return unreachable_core(app, error),
    };
    let core_process = core.pid.and_then(procs::core_process);

    let programs = block_on(core.programs());
    if let Some(text) = question(programs.as_ref().ok())
        && !confirm(app, &text, "종료")
    {
        return false;
    }

    let Some(core_process) = core_process else {
        return unidentified(app, core);
    };
    // Read now: a core that does not end cannot say, and a process whose parent ends is
    // moved under another and would not be found under the core afterwards.
    let under = procs::under_core(&core_process);
    window::close(app);
    let ending = block_on(core.shutdown(CORE_EXIT_WAIT, &core_process));
    if ending.ended {
        let mut watch = under.clone().unwrap_or_default();
        watch.extend(ending.listed);
        let left = block_on(still_running_after(&watch));
        report(app, &left, under.is_none());
        return true;
    }
    let Some(own) = core_client::own_core(Some(core_process.pid)) else {
        let text = "티모 코어가 5초 안에 끝나지 않았습니다.\n\
                    이 창이 띄운 코어가 아니어서 강제로 끝내지 않습니다. \
                    트레이 아이콘은 남겨 둡니다.";
        inform(app, text);
        return false;
    };
    let text = "티모 코어가 5초 안에 끝나지 않았습니다.\n강제로 끝낼까요?";
    if !confirm(app, text, "강제로 끝내기") {
        return false;
    }
    force_end(app, &own, under, ending.listed)
}

/// The OS did not report the process behind the channel, or it is not `timo-core`: the
/// core can be asked to end, and whether it did cannot be checked.
fn unidentified(app: &AppHandle, core: Core) -> bool {
    window::close(app);
    block_on(core.ask_to_end(CORE_EXIT_WAIT));
    let text = "티모 코어에 끝내라고 요청했지만, 그 프로세스를 확인하지 못해 끝났는지 알 수 없습니다.\n\
                트레이 아이콘은 남겨 둡니다. 다시 「완전히 종료」를 누르면 확인합니다.";
    inform(app, text);
    false
}

/// The core could not be reached. A core this window started that took the connection but
/// does not answer is stuck, and ending it is offered at once (DEC-0290 2). Otherwise only
/// the window and the tray icon can be closed. Returns whether to end the app.
fn unreachable_core(app: &AppHandle, error: ReachError) -> bool {
    let reason = core_client::describe(&error);
    if let ReachError::NoAnswer { core_pid } = error
        && let Some(own) = core_client::own_core(core_pid)
    {
        return stuck(app, &reason, &own);
    }
    let text = format!(
        "티모 코어에 붙지 못해, 터미널에서 실행 중인 프로그램이 있는지 알아내지 못했습니다.\n\
         {reason}\n\n창과 트레이 아이콘만 닫을까요? 코어는 끝내지 못합니다."
    );
    confirm(app, &text, "닫기")
}

/// Offers to end a core this window started that cannot be asked to end.
fn stuck(app: &AppHandle, reason: &str, core: &OwnCore) -> bool {
    let text =
        format!("{reason}\n강제로 끝낼까요? 터미널에서 돌던 것도 함께 끝나고 되살릴 수 없습니다.");
    if !confirm(app, &text, "강제로 끝내기") {
        return false;
    }
    let under = core.process.as_ref().and_then(procs::under_core);
    window::close(app);
    force_end(app, core, under, Vec::new())
}

/// Ends the core this window started, then names what still runs a moment later: the
/// processes read under it before, and those it listed. The core itself has ended when
/// `end_own_core` says so: the window saw its child process end. Returns whether the app
/// should end: not if the core could not be ended.
fn force_end(
    app: &AppHandle,
    core: &OwnCore,
    under: Option<Vec<ProgramInfo>>,
    listed: Vec<ProgramInfo>,
) -> bool {
    if let Err(why) = block_on(core_client::end_own_core(core.pid)) {
        inform(app, &format!("{why}\n트레이 아이콘은 남겨 둡니다."));
        return false;
    }
    let mut watch = under.clone().unwrap_or_default();
    watch.extend(listed);
    let left = block_on(still_running_after(&watch));
    report(app, &left, under.is_none());
    true
}

/// Tells what still runs after the core ended, and whether that list may be short.
fn report(app: &AppHandle, left: &Left, not_read: bool) {
    if let Some(text) = left_text(left, not_read) {
        inform(app, &text);
    }
}

fn left_text(left: &Left, not_read: bool) -> Option<String> {
    let mut lines = Vec::new();
    if !left.running.is_empty() {
        lines.push(format!(
            "종료한 뒤에도 다음 프로그램이 돌고 있습니다.\n{}",
            names(&left.running)
        ));
    }
    if !left.unknown.is_empty() {
        lines.push(format!(
            "다음 프로그램은 끝났는지 확인하지 못했습니다.\n{}",
            names(&left.unknown)
        ));
    }
    if not_read {
        lines.push(
            "코어 아래의 프로그램을 미리 읽지 못해, 모두 끝났는지는 확인하지 못했습니다.".into(),
        );
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Ending the core closes the terminal, and the programs in it usually end within a moment.
/// Waits up to two seconds for that, then returns those still running or not described.
async fn still_running_after(programs: &[ProgramInfo]) -> Left {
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
    fn what_still_runs_is_named_and_an_unread_list_is_said() {
        assert_eq!(left_text(&Left::default(), false), None);
        let left = Left {
            running: vec![program("timo-core.exe"), program("ping")],
            unknown: Vec::new(),
        };
        let text = left_text(&left, false).unwrap();
        assert!(text.contains("「timo-core.exe」, 「ping」"), "{text}");
        let text = left_text(&Left::default(), true).unwrap();
        assert!(text.contains("확인하지 못했습니다"), "{text}");
    }

    #[test]
    fn a_program_not_described_is_named_as_not_checked() {
        let left = Left {
            running: Vec::new(),
            unknown: vec![program("node")],
        };
        let text = left_text(&left, false).unwrap();
        assert!(
            text.contains("끝났는지 확인하지 못했습니다.\n「node」"),
            "{text}"
        );
        assert!(!text.contains("돌고 있습니다"), "{text}");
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
