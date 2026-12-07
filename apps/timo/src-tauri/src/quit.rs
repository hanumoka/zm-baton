//! 「완전히 종료」 (zm-docs DEC-0290 2, DEC-0300).
//!
//! 1. Wait for a core that is being started, and start none until this flow ends.
//! 2. Ask the core which programs run in the terminal besides the shell, and always ask the
//!    person before going on, also when only the shell runs. The question names what runs, or
//!    says that it could not be found out, and says that everything that runs in the terminal
//!    ends, listed or not: agreeing is agreeing to that (DEC-0300).
//! 3. Read the processes under the core, close the window, and ask the core to end the
//!    terminal, everything in it, and itself.
//! 4. Wait for the core's process to end. If it has not ended within eight seconds, offer
//!    「강제로 끝내기」, only for a core this window started (see `core_client`).
//! 5. Name what still runs: the processes read in step 3, those the person was shown, and
//!    those the core listed when it began to end. A process the OS does not describe is named as not checked,
//!    never as ended. Each list that could not be read is named, with when it was read
//!    (`Gaps`), and the check is said to be incomplete. If the core did not say that it read
//!    the terminal's output to its end, that is said too: the window was closed in step 3.
//! 6. End the app, which removes the tray icon.
//!
//! A core that takes the connection but never answers is stuck: 「강제로 끝내기」 is offered
//! for it at once, since it could not answer step 2 either. So is a core this window started
//! that never opened the channel. With no core at all, the person is still asked before the
//! app ends (DEC-0300 1).
//!
//! Runs on its own thread: native dialogs block and must not run on the main thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::AppHandle;
use tauri::async_runtime::block_on;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use timo_core::procs::Liveness;
use timo_ipc::{ConnectError, Earlier, ProgramInfo, Programs};

use crate::core_client::{self, Core, Ending, OwnCore, ReachError};
use crate::procs::{self, Left};
use crate::window;

static QUITTING: AtomicBool = AtomicBool::new(false);
/// How long the window waits for the core to end once it asked it to. Not a bound on the
/// core's end (round 11 of the PR #64 review, finding 144). The core's fixed waits add up to
/// five and a half seconds: a second each to send `ShuttingDown` and `Finished`, three in
/// `timo_core::terminal::Ending::finish` (two for the programs and the output, one for the
/// job) and half a second for its connections. Four steps have no fixed bound: listing what
/// runs, a pass that checks whether the listed programs ended (round 12, finding 154), ending
/// them one by one when the job could not be ended, and waiting for the terminal's output to
/// end (round 12, finding 147). When they take longer, the eight seconds pass and
/// 「강제로 끝내기」 is offered.
const CORE_EXIT_WAIT: Duration = Duration::from_secs(8);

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
                None => {
                    let (text, ok) = no_core_question(&block_on(core_client::earlier_core()));
                    closing(app, confirm(app, &text, ok))
                }
            };
        }
        Err(error) => return unreachable_core(app, error),
    };
    let core_process = core.pid.and_then(procs::core_process);

    let programs = block_on(core.programs()).ok();
    let Some(shown) = ask(app, programs.as_ref()) else {
        return false;
    };

    let Some(core_process) = core_process else {
        return unidentified(app, core, &shown);
    };
    // Read now: a core that does not end cannot say, and a process whose parent ends is
    // moved under another and would not be found under the core afterwards.
    let under = procs::under_core(&core_process);
    window::close(app);
    let (listed, output, last) = match block_on(core.shutdown(CORE_EXIT_WAIT, &core_process)) {
        Ending::Ended {
            listed,
            output_read_to_end,
        } => {
            let watch = procs::with_kept(watched(&under, &listed, &shown.programs));
            let left = block_on(procs::still_running_after(&watch));
            let gaps = Gaps {
                output: Output::from(output_read_to_end),
                ..gaps(&under, Some(&listed), &shown)
            };
            report(app, &left, &gaps);
            return true;
        }
        Ending::NotEnded {
            listed,
            output_read_to_end,
            last,
        } => (listed, Output::from(output_read_to_end), last),
    };
    let late = late_text(listed.is_some(), output, last);
    let listed = listed.unwrap_or(Programs {
        known: false,
        programs: Vec::new(),
    });
    let Some(own) = core_client::own_core(Some(core_process.pid)) else {
        procs::keep_for_later(&watched(&under, &listed, &shown.programs));
        let text = format!(
            "{late}\n이 창이 띄운 코어가 아니어서 강제로 끝내지 않습니다. \
             트레이 아이콘은 남겨 둡니다. {AGAIN}"
        );
        inform(app, &text);
        return false;
    };
    let text = format!("{late}\n{FORCE_QUESTION}");
    if !confirm(app, &text, "강제로 끝내기") {
        procs::keep_for_later(&watched(&under, &listed, &shown.programs));
        return false;
    }
    // What the core said before it was ended by force (round 12 of the PR #64 review, finding
    // 153).
    force_end(app, &own, &under, Some(&listed), &shown, output)
}

/// What the question to end the core by force says it does (round 13 of the PR #64 review,
/// finding 165). The window ends the core only: what the core has not ended yet, a program
/// outside the console among them, may go on, and what the core has not read or sent yet is
/// lost. Once the core ended, what still runs of the programs read so far is named
/// (`force_end`), and only of those (round 14, finding 174).
const FORCE_QUESTION: &str = "강제로 끝낼까요? 티모 코어 프로세스만 끝냅니다. \
     코어가 아직 끝내지 못한 프로그램은 남을 수 있고, \
     아직 창에 보내지 못한 터미널 출력과 기록은 사라져 되살릴 수 없습니다. \
     끝낸 뒤에는 그동안 읽어 둔 프로그램 가운데 아직 도는 것을 알려 드립니다. \
     목록에 없던 프로그램은 확인하지 못합니다.";

/// Said when a request to quit goes back without ending the core: what the next one checks
/// (round 14 of the PR #64 review, finding 174).
const AGAIN: &str = "「완전히 종료」를 다시 누르면, 이번에 읽어 둔 프로그램 가운데 \
     아직 도는 것도 확인합니다. 그때 코어가 이미 끝났어도 확인합니다.";

/// What happened in the eight seconds, said before the question. The core answers twice: what
/// it listed when it began to end (`ShuttingDown`, `listed`) and, once it ended the terminal,
/// whether it read the output (`Finished`, `output`). An answer that came means it began to
/// end, though the list may be missing (round 13 of the PR #64 review, finding 161).
fn late_text(listed: bool, output: Output, last: Option<Liveness>) -> String {
    let answered = listed || output != Output::NotSaid;
    let mut text = String::from(match (answered, last) {
        (true, Some(Liveness::Running)) => {
            "티모 코어가 끝내기 시작했지만 8초 안에 끝나지 않았습니다."
        }
        (true, None) => {
            "티모 코어가 끝내기 시작했지만, 8초 안에 끝났는지 확인하지 못했습니다. \
             코어가 연결을 닫지 않아 운영체제에 아직 묻지 않았습니다."
        }
        (true, Some(_)) => {
            "티모 코어가 끝내기 시작했지만, 8초 안에 끝났는지 확인하지 못했습니다. \
             운영체제가 그 프로세스를 알려 주지 않았습니다."
        }
        // The eight seconds cover the core's own check of what runs and its end.
        (false, _) => {
            "티모 코어가 8초 안에 답하지 않았습니다. \
             무엇이 실행 중인지 확인하던 중이었을 수 있습니다."
        }
    });
    if answered && !listed {
        text.push_str(" 코어가 끝내기 시작할 때 터미널에서 실행 중인 것의 목록은 받지 못했습니다.");
    }
    text.push_str(not_read_text(output));
    text
}

/// A sentence to add when the core said it could not read the output to its end; empty
/// otherwise. Read before the core ended, if it did (round 12, finding 153).
fn not_read_text(output: Output) -> &'static str {
    match output {
        Output::NotRead => {
            " 코어는 터미널의 마지막 출력을 끝까지 읽지 못했다고 알렸습니다. \
             마지막에 나온 내용이 빠졌을 수 있습니다."
        }
        Output::Read | Output::NotSaid => "",
    }
}

/// The OS did not report the process behind the channel, or it is not `timo-core`: the
/// core can be asked to end, and whether it did cannot be checked.
fn unidentified(app: &AppHandle, mut core: Core, shown: &Shown) -> bool {
    window::close(app);
    let output = Output::from(block_on(core.ask_to_end_unchecked(CORE_EXIT_WAIT)));
    procs::keep_for_later(&shown.programs);
    let text = format!(
        "티모 코어에 끝내라고 요청했지만, 그 프로세스를 확인하지 못해 끝났는지 알 수 없습니다.{}\n\
         트레이 아이콘은 남겨 둡니다. {AGAIN}",
        not_read_text(output)
    );
    inform(app, &text);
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
    closing(app, confirm(app, &text, "닫기"))
}

/// Offers to end a core this window started that cannot be asked to end.
fn stuck(app: &AppHandle, reason: &str, core: &OwnCore) -> bool {
    let text = format!("{reason}\n{FORCE_QUESTION}");
    if !confirm(app, &text, "강제로 끝내기") {
        return false;
    }
    let under = core.process.as_ref().and_then(procs::under_core);
    window::close(app);
    force_end(app, core, &under, None, &Shown::default(), Output::NotSaid)
}

/// Ends the core this window started, then names what still runs a moment later (see
/// `watched`). The core itself has ended when `end_own_core` says so: the window saw its
/// child process end. `listed` is what the core listed, None if it was not asked; `output`
/// what it said of the terminal's output before. Returns whether the app should end: not if
/// the core could not be ended.
fn force_end(
    app: &AppHandle,
    core: &OwnCore,
    under: &Option<Vec<ProgramInfo>>,
    listed: Option<&Programs>,
    shown: &Shown,
    output: Output,
) -> bool {
    let empty = Programs {
        known: true,
        programs: Vec::new(),
    };
    let watch = watched(under, listed.unwrap_or(&empty), &shown.programs);
    if let Err(why) = block_on(core_client::end_own_core(core.pid)) {
        procs::keep_for_later(&watch);
        inform(app, &format!("{why}\n트레이 아이콘은 남겨 둡니다. {AGAIN}"));
        return false;
    }
    let left = block_on(procs::still_running_after(&procs::with_kept(watch)));
    // A core ended by force before it said whether it read the output to its end did not
    // say; one that said it read it ended while it let go of its connections.
    let gaps = Gaps {
        output,
        ..gaps(under, listed, shown)
    };
    report(app, &left, &gaps);
    true
}

/// What the person was shown when asked.
#[derive(Debug, Default)]
struct Shown {
    programs: Vec<ProgramInfo>,
    /// The question said that what ran could not be found out.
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
    /// Whether the core read the terminal's output to its end.
    output: Output,
}

/// Whether the core said that it read the terminal's output to its end before it ended.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Output {
    #[default]
    Read,
    /// It said it could not.
    NotRead,
    /// It did not say: it was ended by force, or it closed the connection before.
    NotSaid,
}

impl From<Option<bool>> for Output {
    fn from(said: Option<bool>) -> Self {
        match said {
            Some(true) => Self::Read,
            Some(false) => Self::NotRead,
            None => Self::NotSaid,
        }
    }
}

fn gaps(under: &Option<Vec<ProgramInfo>>, listed: Option<&Programs>, shown: &Shown) -> Gaps {
    Gaps {
        asked: shown.unknown,
        under: under.is_none(),
        listed: listed.is_none_or(|listed| !listed.known),
        output: Output::Read,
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
    match gaps.output {
        Output::Read => {}
        Output::NotRead => lines.push(
            "티모 코어가 터미널을 끝내는 동안 나온 마지막 출력을 끝까지 읽지 못했습니다. \
             마지막에 나온 내용이 빠졌을 수 있습니다."
                .into(),
        ),
        Output::NotSaid => lines.push(
            "티모 코어가 터미널의 마지막 출력을 끝까지 읽었는지 알리지 않았습니다. \
             마지막에 나온 내용이 빠졌을 수 있습니다."
                .into(),
        ),
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The app ends, if the person `agreed`, with no core to end: what an earlier request kept
/// (`procs::keep_for_later`) is checked first (round 14 of the PR #64 review, finding 174).
fn closing(app: &AppHandle, agreed: bool) -> bool {
    if agreed {
        let kept = procs::with_kept(Vec::new());
        if !kept.is_empty() {
            let left = block_on(procs::still_running_after(&kept));
            report(app, &left, &Gaps::default());
        }
    }
    agreed
}

/// Asks before quitting, always (DEC-0300). Returns what the person was shown, or None if
/// they did not agree.
fn ask(app: &AppHandle, programs: Option<&Programs>) -> Option<Shown> {
    if !confirm(app, &question(programs), "종료") {
        return None;
    }
    Some(shown(programs))
}

/// What the question about `programs` showed.
fn shown(programs: Option<&Programs>) -> Shown {
    match programs {
        Some(programs) if programs.known => Shown {
            programs: programs.programs.clone(),
            unknown: false,
        },
        _ => Shown {
            programs: Vec::new(),
            unknown: true,
        },
    }
}

/// Said in every question: agreeing ends everything that runs in the terminal (DEC-0300 2).
const EVERYTHING_ENDS: &str = "목록에 없더라도 이 터미널에서 도는 것은 모두 끝납니다.";

/// The question when no core of this build runs, and its button: only the app ends. 「취소」
/// keeps the app and its tray icon. It says there is no terminal only when no core of an
/// earlier build runs either: that one cannot be asked to end, and its terminal goes on
/// (round 11 of the PR #64 review, finding 139).
fn no_core_question(earlier: &Earlier) -> (String, &'static str) {
    const CLOSE: &str =
        "티모 창과 트레이 아이콘을 닫을까요? 그 통로를 연 프로세스는 그대로 둡니다.";
    match earlier {
        Earlier::NotRunning => (
            "티모 코어가 돌고 있지 않아 열려 있는 터미널이 없습니다.\n\
             티모를 완전히 종료할까요? 창과 트레이 아이콘이 닫힙니다."
                .into(),
            "종료",
        ),
        // Only who serves the pipe is known (round 13 of the PR #64 review, finding 160).
        Earlier::Running { pid } => (
            format!(
                "이 판의 티모 코어는 돌고 있지 않습니다. 그런데 이전 판의 티모 코어가 쓰던 통로를 \
                 이 Windows 세션의 프로세스 {pid}가 열고 있습니다. 이전 판의 티모 코어일 수 있지만 \
                 확인하지 않았고, 열려 있는 터미널이 있는지도 알 수 없습니다. \
                 이 창은 그 프로세스에 끝내라고 하지 않습니다.\n{CLOSE}"
            ),
            "닫기",
        ),
        Earlier::Unknown(why) => (
            format!(
                "이 판의 티모 코어는 돌고 있지 않습니다. 이전 판의 티모 코어 통로가 있지만 \
                 누가 열었는지 확인하지 못해, 열려 있는 터미널이 있는지 알 수 없습니다. ({why})\n{CLOSE}"
            ),
            "닫기",
        ),
    }
}

/// The question to ask before quitting: what runs in the terminal as far as the core could
/// tell, and that everything in it ends.
fn question(programs: Option<&Programs>) -> String {
    let what = match programs {
        Some(programs) if programs.known && programs.programs.is_empty() => {
            "터미널에서 실행 중인 프로그램: 셸 말고는 보이지 않습니다.".to_string()
        }
        Some(programs) if programs.known => {
            format!(
                "터미널에서 실행 중인 프로그램: {}",
                names(&programs.programs)
            )
        }
        _ => "터미널에서 실행 중인 프로그램을 알아내지 못했습니다.".to_string(),
    };
    format!("{what}\n{EVERYTHING_ENDS}\n끝난 것은 되살릴 수 없습니다. 티모를 완전히 종료할까요?")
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
    fn every_question_says_that_everything_in_the_terminal_ends() {
        let idle = Programs {
            known: true,
            programs: vec![],
        };
        let running = Programs {
            known: true,
            programs: vec![program("claude"), program("claude")],
        };
        let unknown = Programs {
            known: false,
            programs: vec![],
        };
        for programs in [Some(&idle), Some(&running), Some(&unknown), None] {
            let text = question(programs);
            assert!(text.contains(EVERYTHING_ENDS), "{text}");
        }
        assert!(question(Some(&idle)).contains("셸 말고는 보이지 않습니다"));
        let text = question(Some(&running));
        assert!(text.contains("실행 중인 프로그램: 「claude」\n"), "{text}");
        assert!(question(Some(&unknown)).contains("알아내지 못했습니다"));
        assert!(question(None).contains("알아내지 못했습니다"));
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
    fn what_was_shown_is_kept_and_an_unknown_list_is_marked() {
        let running = Programs {
            known: true,
            programs: vec![program("ping")],
        };
        let kept = shown(Some(&running));
        assert_eq!(kept.programs, vec![program("ping")]);
        assert!(!kept.unknown);
        let unknown = Programs {
            known: false,
            programs: vec![program("ping")],
        };
        assert!(shown(Some(&unknown)).unknown);
        assert!(shown(Some(&unknown)).programs.is_empty());
        assert!(shown(None).unknown);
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
        // A question that could not say what ran is kept, even when every later list was
        // read.
        let asked = Shown {
            programs: vec![p(5)],
            unknown: true,
        };
        assert!(gaps(&Some(vec![]), Some(&listed), &asked).asked);
    }

    /// The window was closed before the core was asked to end: the last message is where
    /// the person learns that the terminal's last output was not read (round 11, finding 138).
    #[test]
    fn an_output_not_read_to_its_end_is_said_after_the_quit() {
        assert_eq!(Output::from(Some(true)), Output::Read);
        assert_eq!(Output::from(Some(false)), Output::NotRead);
        assert_eq!(Output::from(None), Output::NotSaid);
        let read = Gaps::default();
        assert_eq!(left_text(&Left::default(), &read), None);
        for (output, says) in [
            (Output::NotRead, "끝까지 읽지 못했습니다"),
            (Output::NotSaid, "끝까지 읽었는지 알리지 않았습니다"),
        ] {
            let gaps = Gaps {
                output,
                ..Gaps::default()
            };
            let text = left_text(&Left::default(), &gaps).unwrap();
            assert!(text.contains(says), "{text}");
            assert!(text.contains("빠졌을 수 있습니다"), "{text}");
            assert!(!text.contains("모두 끝났는지"), "{text}");
        }
    }

    /// With no core of this build, the question says there is no terminal only when no core
    /// of an earlier build runs either (round 11, finding 139).
    #[test]
    fn no_terminal_is_said_only_when_no_earlier_core_runs() {
        let (none, ok) = no_core_question(&Earlier::NotRunning);
        assert!(none.contains("열려 있는 터미널이 없습니다"), "{none}");
        assert_eq!(ok, "종료");
        for earlier in [
            Earlier::Running { pid: 4321 },
            Earlier::Unknown("why".into()),
        ] {
            let (text, ok) = no_core_question(&earlier);
            assert!(!text.contains("터미널이 없습니다"), "{text}");
            assert!(text.contains("그대로 둡니다"), "{text}");
            // Neither that it is a core nor that a terminal is open is known (round 13,
            // finding 160).
            assert!(!text.contains("터미널이 열려 있습니다"), "{text}");
            assert_eq!(ok, "닫기");
        }
        assert!(
            no_core_question(&Earlier::Running { pid: 4321 })
                .0
                .contains("4321")
        );
    }

    /// What happened in the eight seconds follows the answers that came: the list only, the
    /// output only, both or none (round 13 of the PR #64 review, finding 161).
    #[test]
    fn the_late_notice_says_which_answers_came() {
        let none = late_text(false, Output::NotSaid, None);
        assert!(none.contains("8초 안에 답하지 않았습니다"), "{none}");
        assert!(!none.contains("읽지 못했다고"), "{none}");
        for output in [Output::Read, Output::NotRead] {
            let finished_only = late_text(false, output, None);
            assert!(
                !finished_only.contains("답하지 않았습니다"),
                "{finished_only}"
            );
            assert!(
                finished_only.contains("끝내기 시작했지만"),
                "{finished_only}"
            );
            assert!(
                finished_only.contains("목록은 받지 못했습니다"),
                "{finished_only}"
            );
            assert_eq!(
                finished_only.contains("읽지 못했다고 알렸습니다"),
                output == Output::NotRead,
                "{finished_only}"
            );
        }
        let both = late_text(true, Output::NotRead, Some(Liveness::Running));
        assert!(both.contains("8초 안에 끝나지 않았습니다"), "{both}");
        assert!(!both.contains("목록은 받지 못했습니다"), "{both}");
        assert!(both.contains("읽지 못했다고 알렸습니다"), "{both}");
        let listed_only = late_text(true, Output::NotSaid, Some(Liveness::Unknown));
        assert!(
            listed_only.contains("운영체제가 그 프로세스를"),
            "{listed_only}"
        );
        assert!(!listed_only.contains("읽지 못했다고"), "{listed_only}");
    }

    /// The question to end the core by force does not say that what ran in the terminal ends
    /// with it (round 13, finding 165).
    #[test]
    fn the_force_question_says_only_the_core_is_ended() {
        assert!(FORCE_QUESTION.contains("코어 프로세스만 끝냅니다"));
        assert!(FORCE_QUESTION.contains("남을 수 있고"));
        assert!(!FORCE_QUESTION.contains("함께 끝나고"));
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
