//! 「완전히 종료」 (zm-docs DEC-0290 2).
//!
//! 1. Wait for a core that is being started, and start none until this flow ends.
//! 2. Ask the core which programs run in the terminal besides the shell. If any, or if that
//!    cannot be found out, ask before going on.
//! 3. Read the processes under the core, close the window, and ask the core to end the
//!    terminal and itself, naming what the person agreed to end. If something else runs by
//!    then, the core ends nothing and says what runs: ask again with that, and repeat.
//! 4. Wait for the core's process to end. If it has not ended within five seconds, offer
//!    「강제로 끝내기」, only for a core this window started (see `core_client`).
//! 5. Name what still runs: the processes read in step 3, those the person was shown, and
//!    those the core listed. A process the OS does not describe is named as not checked,
//!    never as ended. Each list that could not be read is named, with when it was read
//!    (`Gaps`), and the check is said to be incomplete.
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
use timo_core::procs::Liveness;
use timo_ipc::{Agreed, ConnectError, ProgramInfo, Programs};

use crate::core_client::{self, Core, Ending, OwnCore, ReachError};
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

    let programs = block_on(core.programs()).ok();
    let mut shown = Shown::default();
    let Some(mut agreed) = ask(app, programs.as_ref(), false, &mut shown) else {
        return false;
    };

    let Some(core_process) = core_process else {
        return unidentified(app, core, agreed, &mut shown);
    };
    // Read now: a core that does not end cannot say, and a process whose parent ends is
    // moved under another and would not be found under the core afterwards.
    let under = procs::under_core(&core_process);
    window::close(app);
    let listed = loop {
        match block_on(core.shutdown(&agreed, CORE_EXIT_WAIT, &core_process)) {
            Ending::Changed(programs) => match ask(app, Some(&programs), true, &mut shown) {
                Some(again) => agreed = again,
                None => return false,
            },
            Ending::Ended(listed) => {
                let watch = watched(&under, &listed, &shown.programs);
                let left = block_on(still_running_after(&watch));
                report(app, &left, &gaps(&under, Some(&listed), &shown));
                return true;
            }
            Ending::NotEnded { listed, last } => break (listed, last),
        }
    };
    let (listed, last) = listed;
    // The five seconds cover the core's own check of what runs and its end.
    let late = match (&listed, last) {
        (Some(_), Some(Liveness::Running)) => {
            "티모 코어가 끝내기 시작했지만 5초 안에 끝나지 않았습니다."
        }
        (Some(_), None) => {
            "티모 코어가 끝내기 시작했지만, 5초 안에 끝났는지 확인하지 못했습니다. \
             코어가 연결을 닫지 않아 운영체제에 아직 묻지 않았습니다."
        }
        (Some(_), Some(_)) => {
            "티모 코어가 끝내기 시작했지만, 5초 안에 끝났는지 확인하지 못했습니다. \
             운영체제가 그 프로세스를 알려 주지 않았습니다."
        }
        (None, _) => {
            "티모 코어가 5초 안에 답하지 않았습니다. \
             무엇이 실행 중인지 다시 확인하던 중이었을 수 있습니다."
        }
    };
    let listed = listed.unwrap_or(Programs {
        known: false,
        programs: Vec::new(),
    });
    let Some(own) = core_client::own_core(Some(core_process.pid)) else {
        let text = format!(
            "{late}\n이 창이 띄운 코어가 아니어서 강제로 끝내지 않습니다. \
             트레이 아이콘은 남겨 둡니다."
        );
        inform(app, &text);
        return false;
    };
    let text =
        format!("{late}\n강제로 끝낼까요? 터미널에서 돌던 것도 함께 끝나고 되살릴 수 없습니다.");
    if !confirm(app, &text, "강제로 끝내기") {
        return false;
    }
    force_end(app, &own, &under, Some(&listed), &shown)
}

/// The OS did not report the process behind the channel, or it is not `timo-core`: the
/// core can be asked to end, and whether it did cannot be checked.
fn unidentified(app: &AppHandle, mut core: Core, mut agreed: Agreed, shown: &mut Shown) -> bool {
    window::close(app);
    while let Some(programs) = block_on(core.ask_to_end_unchecked(&agreed, CORE_EXIT_WAIT)) {
        match ask(app, Some(&programs), true, shown) {
            Some(again) => agreed = again,
            None => return false,
        }
    }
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
    force_end(app, core, &under, None, &Shown::default())
}

/// Ends the core this window started, then names what still runs a moment later (see
/// `watched`). The core itself has ended when `end_own_core` says so: the window saw its
/// child process end. `listed` is what the core listed, None if it was not asked. Returns
/// whether the app should end: not if the core could not be ended.
fn force_end(
    app: &AppHandle,
    core: &OwnCore,
    under: &Option<Vec<ProgramInfo>>,
    listed: Option<&Programs>,
    shown: &Shown,
) -> bool {
    if let Err(why) = block_on(core_client::end_own_core(core.pid)) {
        inform(app, &format!("{why}\n트레이 아이콘은 남겨 둡니다."));
        return false;
    }
    let empty = Programs {
        known: true,
        programs: Vec::new(),
    };
    let left = block_on(still_running_after(&watched(
        under,
        listed.unwrap_or(&empty),
        &shown.programs,
    )));
    report(app, &left, &gaps(under, listed, shown));
    true
}

/// What the person was shown, over every question of this flow.
#[derive(Debug, Default)]
struct Shown {
    programs: Vec<ProgramInfo>,
    /// A question said that what ran could not be found out.
    unknown: bool,
}

/// The programs to check after the core ended: those read under the core before, those the
/// core listed when it began to end, and those the person was shown, each once.
fn watched(
    under: &Option<Vec<ProgramInfo>>,
    listed: &Programs,
    shown: &[ProgramInfo],
) -> Vec<ProgramInfo> {
    let mut watch: Vec<ProgramInfo> = Vec::new();
    let all = under.iter().flatten().chain(&listed.programs).chain(shown);
    for program in all {
        if !watch.contains(program) {
            watch.push(program.clone());
        }
    }
    watch
}

/// Which lists of what ran could not be read. Each one means that what still runs may be more
/// than the programs checked, and the final message names it, with when it was read.
#[derive(Debug, Default, PartialEq, Eq)]
struct Gaps {
    /// When the person was asked.
    asked: bool,
    /// The processes under the core, read before it was asked to end.
    under: bool,
    /// What ran under the shell when the core began to end: not read, or the core was not
    /// asked or did not say.
    listed: bool,
}

fn gaps(under: &Option<Vec<ProgramInfo>>, listed: Option<&Programs>, shown: &Shown) -> Gaps {
    Gaps {
        asked: shown.unknown,
        under: under.is_none(),
        listed: listed.is_none_or(|listed| !listed.known),
    }
}

/// Tells what still runs after the core ended, and which lists could not be read.
fn report(app: &AppHandle, left: &Left, gaps: &Gaps) {
    if let Some(text) = left_text(left, gaps) {
        inform(app, &text);
    }
}

fn left_text(left: &Left, gaps: &Gaps) -> Option<String> {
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
    let mut not_read = Vec::new();
    if gaps.asked {
        not_read.push("종료를 물을 때 터미널에서 실행 중인 것을 알아내지 못했습니다.");
    }
    if gaps.under {
        not_read.push("코어에 끝내라고 하기 전에 코어 아래의 프로그램을 읽지 못했습니다.");
    }
    if gaps.listed {
        not_read.push(
            "코어가 끝나기 시작할 때 터미널에서 실행 중인 것의 목록을 코어에게서 받지 못했습니다.",
        );
    }
    if !not_read.is_empty() {
        lines.push(format!(
            "{}\n그래서 그때 돌던 것이 모두 끝났는지는 확인하지 못했습니다.",
            not_read.join("\n")
        ));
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

/// Asks before quitting if something runs, or if that cannot be found out. Returns what the
/// person agreed to end, or None if they did not agree. `again`: the core found something
/// else running after they last agreed. What they were shown is added to `shown`.
fn ask(
    app: &AppHandle,
    programs: Option<&Programs>,
    again: bool,
    shown: &mut Shown,
) -> Option<Agreed> {
    let agreed = agreed_to(programs);
    let Some(mut text) = question(programs) else {
        return Some(agreed);
    };
    if again {
        text = format!("종료를 확인한 뒤 터미널에서 실행 중인 것이 바뀌었습니다.\n{text}");
    }
    if !confirm(app, &text, "종료") {
        return None;
    }
    match &agreed {
        Agreed::Only(list) => shown.programs.extend(list.iter().cloned()),
        // Asked because what ran could not be found out (`question`).
        _ => shown.unknown = true,
    }
    Some(agreed)
}

/// What agreeing to the question about `programs` means: these programs, or anything if what
/// runs could not be found out (the question says so).
fn agreed_to(programs: Option<&Programs>) -> Agreed {
    match programs {
        Some(programs) if programs.known => Agreed::Only(programs.programs.clone()),
        _ => Agreed::Anything,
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
    fn what_still_runs_is_named_and_each_unread_list_is_said() {
        let none = Gaps::default();
        assert_eq!(left_text(&Left::default(), &none), None);
        let left = Left {
            running: vec![program("timo-core.exe"), program("ping")],
            unknown: Vec::new(),
        };
        let text = left_text(&left, &none).unwrap();
        assert!(text.contains("「timo-core.exe」, 「ping」"), "{text}");
        assert!(!text.contains("확인하지 못했습니다"), "{text}");

        let when = [
            (
                Gaps {
                    asked: true,
                    ..Gaps::default()
                },
                "종료를 물을 때",
            ),
            (
                Gaps {
                    under: true,
                    ..Gaps::default()
                },
                "코어에 끝내라고 하기 전에",
            ),
            (
                Gaps {
                    listed: true,
                    ..Gaps::default()
                },
                "코어가 끝나기 시작할 때",
            ),
        ];
        for (gaps, said) in when {
            let text = left_text(&Left::default(), &gaps).unwrap();
            assert!(text.contains(said), "{text}");
            assert!(
                text.ends_with("모두 끝났는지는 확인하지 못했습니다."),
                "{text}"
            );
        }
    }

    #[test]
    fn a_program_not_described_is_named_as_not_checked() {
        let left = Left {
            running: Vec::new(),
            unknown: vec![program("node")],
        };
        let text = left_text(&left, &Gaps::default()).unwrap();
        assert!(
            text.contains("끝났는지 확인하지 못했습니다.\n「node」"),
            "{text}"
        );
        assert!(!text.contains("돌고 있습니다"), "{text}");
    }

    #[test]
    fn agreeing_names_the_programs_shown_or_anything_when_unknown() {
        let shown = Programs {
            known: true,
            programs: vec![program("ping")],
        };
        assert_eq!(agreed_to(Some(&shown)), Agreed::Only(vec![program("ping")]));
        // Nothing ran: not asked, and only nothing is agreed.
        let idle = Programs {
            known: true,
            programs: vec![],
        };
        assert_eq!(agreed_to(Some(&idle)), Agreed::Only(vec![]));
        let unknown = Programs {
            known: false,
            programs: vec![],
        };
        assert_eq!(agreed_to(Some(&unknown)), Agreed::Anything);
        assert_eq!(agreed_to(None), Agreed::Anything);
    }

    #[test]
    fn what_was_shown_or_listed_is_checked_and_an_unknown_list_is_said() {
        let p = |pid: u32| ProgramInfo {
            pid,
            name: format!("p{pid}"),
            start_time: 1,
        };
        let listed = Programs {
            known: true,
            programs: vec![p(2), p(3)],
        };
        let watch = watched(&Some(vec![p(1), p(2)]), &listed, &[p(4), p(1)]);
        let pids: Vec<u32> = watch.iter().map(|w| w.pid).collect();
        assert_eq!(pids, vec![1, 2, 3, 4]);

        let shown = Shown::default();
        assert_eq!(gaps(&Some(vec![]), Some(&listed), &shown), Gaps::default());
        // The core was not asked, or did not say: its list was not read either.
        assert!(gaps(&Some(vec![]), None, &shown).listed);
        assert!(gaps(&None, Some(&listed), &shown).under);
        let unknown = Programs {
            known: false,
            programs: vec![],
        };
        assert!(gaps(&Some(vec![]), Some(&unknown), &shown).listed);
        // An earlier question that could not say what ran is kept, even when every later
        // list was read.
        let asked = Shown {
            programs: vec![p(5)],
            unknown: true,
        };
        assert!(gaps(&Some(vec![]), Some(&listed), &asked).asked);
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
