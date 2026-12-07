//! Tests of the quit flow's questions and messages.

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

/// With no channel of this build, the question says only that: a core that ends closes its
/// channel before its process ends (round 11, finding 139; round 17, finding 198).
#[test]
fn without_a_channel_the_question_says_only_that_it_is_not_open() {
    let (none, ok) = no_core_question(&Earlier::NotRunning);
    assert!(none.contains("통로가 열려 있지 않아"), "{none}");
    assert!(none.contains("끝나는 중"), "{none}");
    assert!(!none.contains("터미널이 없습니다"), "{none}");
    assert!(!none.contains("돌고 있지 않아"), "{none}");
    assert!(!none.contains("  "), "{none}");
    assert!(!NO_CHANNEL_OWN.contains("열지 않았습니다"));
    assert_eq!(ok, "종료");
    for earlier in [
        Earlier::Running { pid: 4321 },
        Earlier::Unknown("why".into()),
    ] {
        let (text, ok) = no_core_question(&earlier);
        assert!(!text.contains("터미널이 없습니다"), "{text}");
        assert!(text.contains("그대로 둡니다"), "{text}");
        assert!(!text.contains("돌고 있지 않습니다"), "{text}");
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

/// Requests that went back keep their programs, each once, and what they could not read;
/// the next request takes both once (round 14 of the PR #64 review, finding 174; round 15,
/// findings 182 and 183). Of the output, the worse is kept.
/// What is kept is the window process's own: tests that use it take turns.
static KEPT_IN_TESTS: Mutex<()> = Mutex::new(());

#[test]
fn what_requests_that_went_back_could_not_check_is_kept_for_the_next() {
    let _turn = KEPT_IN_TESTS.lock().unwrap_or_else(|p| p.into_inner());
    said();
    let p = |pid: u32| ProgramInfo {
        pid,
        name: format!("p{pid}"),
        start_time: 1,
    };
    keep_for_later(
        &[p(7), p(8), p(7)],
        Gaps {
            listed: true,
            output: Output::NotSaid,
            ..Gaps::default()
        },
    );
    keep_for_later(
        &[p(8), p(9)],
        Gaps {
            under: true,
            output: Output::Read,
            ..Gaps::default()
        },
    );
    let kept = peek_kept();
    assert_eq!(kept.programs, vec![p(7), p(8), p(9)]);
    assert_eq!(
        kept.gaps,
        Gaps {
            asked: false,
            under: true,
            listed: true,
            output: Output::NotSaid,
        }
    );
    // Kept until the person was told (round 16, finding 192), then given once.
    assert_eq!(peek_kept().programs, kept.programs, "kept until said");
    said();
    let again = peek_kept();
    assert!(
        again.programs.is_empty() && again.gaps == Gaps::default(),
        "given once"
    );

    let not_read = Gaps {
        output: Output::NotRead,
        ..Gaps::default()
    };
    assert_eq!(kept.gaps.or(not_read).output, Output::NotRead);
}

/// What an earlier request could not check is said after this request's, under a lead of
/// its own, also when no program was kept; with no core ended now, what still runs is not
/// said to run after an end (round 15 of the PR #64 review, finding 183).
#[test]
fn what_an_earlier_request_could_not_check_is_said_apart() {
    let earlier = Gaps {
        listed: true,
        output: Output::NotSaid,
        ..Gaps::default()
    };
    let text = after_text(&Left::default(), &Gaps::default(), &earlier, EARLIER).unwrap();
    assert!(
        text.starts_with("앞서 「완전히 종료」를 눌렀을 때 확인하지 못한 것도 있습니다.\n"),
        "{text}"
    );
    assert!(text.contains("목록을 코어에게서 받지 못했습니다"), "{text}");
    assert!(text.contains("알리지 않았습니다"), "{text}");

    let left = Left {
        running: vec![program("ping")],
        unknown: Vec::new(),
    };
    let text = after_text(&left, &Gaps::default(), &Gaps::default(), EARLIER).unwrap();
    assert!(text.starts_with(EARLIER), "{text}");
    assert!(!text.contains("종료한 뒤에도"), "{text}");
    assert_eq!(
        after_text(
            &Left::default(),
            &Gaps::default(),
            &Gaps::default(),
            EARLIER
        ),
        None
    );
}

/// A flow that stops on the way goes back like one the person declined: the app does not
/// end, and what was kept is still kept for the next request (round 16 of the PR #64 review,
/// finding 192).
#[test]
fn a_flow_that_stops_on_the_way_goes_back() {
    assert!(guarded(|| true));
    assert!(!guarded(|| false));
    assert!(!guarded(|| panic!("a dialog could not be shown")));
}

/// What was kept is let go of only once the person saw it: a dialog that was not shown, or
/// closed without 「확인」, leaves it for the next request, and the app does not end (round 17
/// of the PR #64 review, finding 201).
#[test]
fn what_the_person_may_not_have_seen_is_kept() {
    let _turn = KEPT_IN_TESTS.lock().unwrap_or_else(|p| p.into_inner());
    said();
    keep_for_later(&[program("ping")], Gaps::default());
    assert!(!told(Some("text".into()), |_| false));
    assert_eq!(peek_kept().programs, vec![program("ping")], "kept");
    assert!(told(Some("text".into()), |_| true));
    assert!(peek_kept().programs.is_empty(), "let go of once seen");
    keep_for_later(&[program("ping")], Gaps::default());
    assert!(told(None, |_| unreachable!("nothing to show")));
    assert!(peek_kept().programs.is_empty());
}

/// A core this window started is offered to end when its channel stays busy, not only when
/// it took the connection and did not answer (round 18 of the PR #64 review, finding 210). A
/// stuck channel of another process is not, nor a core that closed the connection: the
/// process behind it may be another.
#[test]
fn a_core_this_window_started_is_offered_to_end_when_it_cannot_be_reached() {
    let own = || {
        Some(OwnCore {
            pid: 7,
            process: None,
        })
    };
    let busy = ReachError::Connect(ConnectError::Io(std::io::Error::from_raw_os_error(231)));
    assert!(core_client::describe(&busy).contains("바빠"));
    let pid = |error: &ReachError, by_pid: fn(Option<u32>) -> Option<OwnCore>| {
        own_unreachable(error, by_pid, own).map(|core| core.pid)
    };
    assert_eq!(pid(&busy, |_| None), Some(7));
    assert_eq!(pid(&ReachError::Closed, |_| None), None);
    let stuck = ReachError::NoAnswer { core_pid: Some(9) };
    assert_eq!(pid(&stuck, |_| None), None, "another process holds it");
    assert_eq!(
        pid(&stuck, |pid| pid.map(|pid| OwnCore { pid, process: None })),
        Some(9)
    );
    assert!(
        own_unreachable(&busy, |_| None, || None).is_none(),
        "none started"
    );
}
