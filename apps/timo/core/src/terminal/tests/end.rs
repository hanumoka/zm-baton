//! Tests of how the terminal ends and waits for its last output (rounds 12 and 13 of the PR #64
//! review): a read that fails or stops, the deadline of the wait for the listed programs, and
//! the request to quit and a window that attaches meanwhile, through the server.

use crate::terminal::session::{drain, wait_until_ended_with};

use super::*;

/// Starts the output thread of a stand-in session whose read fails: the reading is told to the
/// clients, and `drained` says that it failed.
fn failing_output_thread(shared: &Arc<Mutex<Inner>>, drained: &Arc<Drained>) {
    let (shared, drained) = (Arc::clone(shared), Arc::clone(drained));
    thread::spawn(move || {
        let mut reads = Reads::new([Ok(b"seen".as_slice()), Err(io::Error::other("broken"))]);
        if read_output(&mut reads, &shared, 0) {
            drained.set();
        } else {
            drained.set_failed();
        }
    })
    .join()
    .unwrap();
}

/// A read that failed is not taken for an end, by the wait with a deadline either (round 12 of
/// the PR #64 review, finding 146).
#[test]
fn a_read_that_failed_is_not_an_end_of_the_output() {
    let drained = Drained::default();
    let now = std::time::Instant::now();
    assert_eq!(drained.wait_until(now), None, "not set yet");
    drained.set_failed();
    assert_eq!(drained.wait_until(now), Some(false));
    assert!(!drained.wait());
    let ended = Drained::default();
    ended.set();
    assert_eq!(ended.wait_until(now), Some(true));
}

/// An end waits for the terminal's last output however late it comes after the job's end, and
/// every client attached gets it before the end returns (round 12 of the PR #64 review,
/// finding 147).
#[test]
fn an_end_waits_for_the_last_output_and_the_clients_get_it_before_it_returns() {
    let drained = Arc::new(Drained::default());
    let (terminal, _keys, seen) = terminal_with(Arc::clone(&drained));
    let mut live = terminal.attach().unwrap().events;
    let shared = Arc::clone(&terminal.shared);
    let (late, output) = output_thread(&shared, &drained);
    let ending = terminal.begin_end_with(|_| Some(Vec::new()));
    let started = std::time::Instant::now();
    let sender = thread::spawn(move || {
        // Past the two seconds before the job's end and the one for it.
        thread::sleep(Duration::from_millis(3_500));
        late.send(b"late".to_vec()).unwrap();
    });
    assert!(ending.finish(), "the output was read to its end");
    assert!(
        started.elapsed() >= Duration::from_millis(3_500),
        "it waited for the last output"
    );
    assert!(
        seen.closed.load(Ordering::SeqCst),
        "the end closed the console"
    );
    assert_eq!(
        output_of(&events(&mut live)),
        b"late",
        "the client got the last output before the end returned"
    );
    assert!(recorded(&lock(&shared).record).ends_with(b"late"));
    assert!(lock(&shared).problems.is_empty(), "nothing went wrong");
    sender.join().unwrap();
    output.join().unwrap();
}

/// An end whose output could not be read says so to the request and to a later one; the
/// failure itself was told to the clients when it happened, once (round 12 of the PR #64
/// review, finding 146).
#[test]
fn an_end_whose_output_could_not_be_read_says_so_to_every_request() {
    let drained = Arc::new(Drained::default());
    let (terminal, _keys, _seen) = terminal_with(Arc::clone(&drained));
    let mut live = terminal.attach().unwrap().events;
    let shared = Arc::clone(&terminal.shared);
    failing_output_thread(&shared, &drained);
    let first = terminal.begin_end_with(|_| Some(Vec::new()));
    let later = terminal.begin_end_with(|_| panic!("a later request lists nothing"));
    assert!(!first.finish(), "the first request is told");
    assert!(!later.finish(), "the later request is told the same");
    let told = events(&mut live);
    let problems: Vec<&String> = told
        .iter()
        .filter_map(|event| match event {
            Event::Problem(message) => Some(message),
            _ => None,
        })
        .collect();
    assert!(
        matches!(&problems[..], [message] if message.contains("can no longer be read")),
        "{told:?}"
    );
}

/// Quits through the server and returns what the request was told.
async fn quit_through_server(terminal: Terminal) -> Vec<timo_ipc::Control> {
    use futures_util::{SinkExt, StreamExt};
    use timo_ipc::{Control, Frame, FrameCodec, PROTOCOL_VERSION};
    use tokio_util::codec::Framed;

    let (client, core) = tokio::io::duplex(64 * 1024);
    let stop = Arc::new(tokio::sync::Notify::new());
    let server = tokio::spawn(crate::server::handle(
        Box::new(core),
        Arc::new(terminal),
        Arc::clone(&stop),
        crate::server::attached(),
    ));
    let mut conn = Framed::new(client, FrameCodec::new());
    let hello = Control::Hello {
        protocol: PROTOCOL_VERSION,
        client: "test".into(),
    };
    conn.send(Frame::Control(hello)).await.unwrap();
    conn.send(Frame::Control(Control::Shutdown)).await.unwrap();
    let mut told = Vec::new();
    while let Some(Ok(frame)) = conn.next().await {
        if let Frame::Control(control) = frame {
            told.push(control);
        }
    }
    server.await.unwrap();
    told
}

/// The window closes its attached client before it asks to quit, so the request itself is
/// told, through the server, whether the output was read to its end: false when reading it
/// failed, true when it came late and was read (round 11, finding 138; round 12, findings 146
/// and 147).
#[tokio::test]
async fn the_request_to_quit_is_told_whether_the_output_was_read_to_its_end() {
    use timo_ipc::Control;

    let drained = Arc::new(Drained::default());
    let (terminal, _keys, _seen) = terminal_with(Arc::clone(&drained));
    failing_output_thread(&terminal.shared, &drained);
    let told = quit_through_server(terminal).await;
    assert!(
        matches!(
            &told[..],
            [
                Control::Welcome { .. },
                Control::ShuttingDown(_),
                Control::Finished {
                    output_read_to_end: false
                }
            ]
        ),
        "{told:?}"
    );

    let drained = Arc::new(Drained::default());
    let (terminal, _keys, _seen) = terminal_with(Arc::clone(&drained));
    let (late, output) = output_thread(&terminal.shared, &drained);
    let sender = thread::spawn(move || {
        thread::sleep(Duration::from_millis(3_500));
        late.send(b"late".to_vec()).unwrap();
    });
    let told = quit_through_server(terminal).await;
    assert!(
        matches!(
            &told[..],
            [
                Control::Welcome { .. },
                Control::ShuttingDown(_),
                Control::Finished {
                    output_read_to_end: true
                }
            ]
        ),
        "{told:?}"
    );
    sender.join().unwrap();
    output.join().unwrap();
}

/// A reader whose thread stops in the middle of a read.
struct Panics(Option<Vec<u8>>);

impl Source for Panics {
    fn wait(&mut self) -> io::Result<bool> {
        Ok(true)
    }

    fn take(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        match self.0.take() {
            Some(bytes) => {
                buf[..bytes.len()].copy_from_slice(&bytes);
                Ok(Some(bytes.len()))
            }
            None => panic!("the reading stopped"),
        }
    }
}

/// How a reading ends after its first read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ending {
    NoMoreOutput,
    Fails,
    Panics,
}

/// A reading that reads "a" and the first two bytes of 「한」, then ends as `ending` says:
/// what the clients and the record got, what the clients were told, and what `drained` says.
fn read_then(ending: Ending) -> (Vec<u8>, Vec<u8>, Vec<String>, Option<bool>) {
    const READ: &[u8] = b"a\xed\x95";
    let drained = Arc::new(Drained::default());
    let (terminal, _keys, _seen) = terminal_with(Arc::clone(&drained));
    let mut live = terminal.attach().unwrap().events;
    let (shared, reading) = (Arc::clone(&terminal.shared), Arc::clone(&drained));
    let generation = lock(&shared).generation;
    thread::spawn(move || match ending {
        Ending::NoMoreOutput => drain(&mut Reads::new([Ok(READ)]), &shared, generation, &reading),
        Ending::Fails => drain(
            &mut Reads::new([Ok(READ), Err(io::Error::other("gone"))]),
            &shared,
            generation,
            &reading,
        ),
        Ending::Panics => drain(
            &mut Panics(Some(READ.to_vec())),
            &shared,
            generation,
            &reading,
        ),
    })
    .join()
    .expect("the panic stops in the thread");
    let told = events(&mut live);
    let problems = told
        .iter()
        .filter_map(|event| match event {
            Event::Problem(message) => Some(message.clone()),
            _ => None,
        })
        .collect();
    let record = recorded(&lock(&terminal.shared).record);
    let said = drained.wait_until(std::time::Instant::now());
    (output_of(&told), record, problems, said)
}

/// What a reading read before it ended reaches the clients and the record once, whether the
/// output ended, a read failed or the reading panicked; the character it held back goes on as
/// it is. Only a failure or a panic is told, and only an end of the output says that the
/// output was read to its end (round 14 of the PR #64 review, finding 167).
#[test]
fn what_was_read_before_the_reading_ended_goes_on_however_it_ended() {
    for ending in [Ending::NoMoreOutput, Ending::Fails, Ending::Panics] {
        let (output, record, problems, said) = read_then(ending);
        assert_eq!(output, b"a\xed\x95", "{ending:?}: the clients");
        assert_eq!(record, b"a\xed\x95", "{ending:?}: the record");
        assert_eq!(
            problems.len(),
            usize::from(ending != Ending::NoMoreOutput),
            "{ending:?}: {problems:?}"
        );
        assert_eq!(said, Some(ending == Ending::NoMoreOutput), "{ending:?}");
    }
    let (_, _, problems, _) = read_then(Ending::Panics);
    assert!(
        problems[0].contains("thread reading it stopped"),
        "{problems:?}"
    );
}

/// A thread reading the output that stops before it says how the output ended does not leave
/// an end waiting for ever: the output was not read to its end, the clients are told, and
/// every request to quit gets false (round 13 of the PR #64 review, finding 159).
#[test]
fn a_reading_that_stops_is_an_output_not_read_to_its_end() {
    let drained = Arc::new(Drained::default());
    let (terminal, _keys, _seen) = terminal_with(Arc::clone(&drained));
    let mut live = terminal.attach().unwrap().events;
    let (shared, reading) = (Arc::clone(&terminal.shared), Arc::clone(&drained));
    let generation = lock(&shared).generation;
    thread::spawn(move || drain(&mut Panics(None), &shared, generation, &reading))
        .join()
        .expect("the panic stops in the thread");
    assert_eq!(drained.wait_until(std::time::Instant::now()), Some(false));
    let first = terminal.begin_end_with(|_| Some(Vec::new()));
    let later = terminal.begin_end_with(|_| panic!("a later request lists nothing"));
    assert!(!first.finish());
    assert!(!later.finish());
    let told = events(&mut live);
    assert!(
        told.iter().any(
            |event| matches!(event, Event::Problem(message) if message.contains("thread reading it stopped"))
        ),
        "{told:?}"
    );
}

/// A reader of an earlier generation that panics says that its own reading failed, and tells
/// the terminal of a later shell nothing (round 14 of the PR #64 review, finding 171).
#[test]
fn a_reading_of_an_earlier_shell_that_stops_tells_the_terminal_nothing() {
    let (terminal, _keys, _seen) = terminal();
    let mut live = terminal.attach().unwrap().events;
    let earlier = Arc::new(Drained::default());
    let (shared, reading) = (Arc::clone(&terminal.shared), Arc::clone(&earlier));
    let generation = lock(&shared).generation + 1;
    thread::spawn(move || {
        drain(
            &mut Panics(Some(b"old".to_vec())),
            &shared,
            generation,
            &reading,
        )
    })
    .join()
    .expect("the panic stops in the thread");
    assert_eq!(earlier.wait_until(std::time::Instant::now()), Some(false));
    assert!(events(&mut live).is_empty());
    assert!(lock(&terminal.shared).problems.is_empty());
    assert!(recorded(&lock(&terminal.shared).record).is_empty());
}

/// The wait for the listed programs starts no pass once its deadline passed, and the pass it
/// is in when the deadline passes is its last (round 13 of the PR #64 review, finding 162).
#[test]
fn no_pass_over_the_programs_starts_after_the_deadline() {
    use std::sync::atomic::AtomicUsize;

    let programs: Vec<ProgramInfo> = (1..=8)
        .map(|pid| ProgramInfo {
            pid,
            name: "running.exe".into(),
            start_time: 1,
        })
        .collect();
    let asked = AtomicUsize::new(0);
    let running = |_: &ProgramInfo| {
        asked.fetch_add(1, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(20));
        procs::Liveness::Running
    };
    wait_until_ended_with(&programs, std::time::Instant::now(), running);
    assert_eq!(asked.load(Ordering::SeqCst), 0, "a deadline already passed");

    let deadline = std::time::Instant::now() + Duration::from_millis(300);
    wait_until_ended_with(&programs, deadline, running);
    let late = std::time::Instant::now().saturating_duration_since(deadline);
    // One program is asked per pass while it runs (`any` stops at the first one running).
    assert!(asked.load(Ordering::SeqCst) >= 2, "it asked more than once");
    assert!(
        late < Duration::from_millis(100),
        "{late:?} past the deadline"
    );
}

/// Once an end was taken, a window that attaches is told why it does not get the terminal,
/// through the server, and nothing more; the request to quit still gets the output that comes
/// late (round 13 of the PR #64 review, finding 156).
#[tokio::test]
async fn a_window_that_attaches_while_the_terminal_ends_is_told_why_and_gets_nothing() {
    use futures_util::{SinkExt, StreamExt};
    use timo_ipc::{ATTACH_WHILE_ENDING, Control, Frame, FrameCodec, PROTOCOL_VERSION};
    use tokio_util::codec::Framed;

    let drained = Arc::new(Drained::default());
    let (terminal, _keys, _seen) = terminal_with(Arc::clone(&drained));
    let (late, output) = output_thread(&terminal.shared, &drained);
    let terminal = Arc::new(terminal);
    let stop = Arc::new(tokio::sync::Notify::new());
    let connect = |terminal: &Arc<Terminal>| {
        let (client, core) = tokio::io::duplex(64 * 1024);
        let server = tokio::spawn(crate::server::handle(
            Box::new(core),
            Arc::clone(terminal),
            Arc::clone(&stop),
            crate::server::attached(),
        ));
        (Framed::new(client, FrameCodec::new()), server)
    };
    let hello = || {
        Frame::Control(Control::Hello {
            protocol: PROTOCOL_VERSION,
            client: "test".into(),
        })
    };
    async fn next(conn: &mut Framed<tokio::io::DuplexStream, FrameCodec>) -> Frame {
        tokio::time::timeout(Duration::from_secs(5), conn.next())
            .await
            .expect("a frame in time")
            .expect("a frame")
            .expect("a whole frame")
    }

    let (mut quitting, quit_server) = connect(&terminal);
    quitting.send(hello()).await.unwrap();
    quitting
        .send(Frame::Control(Control::Shutdown))
        .await
        .unwrap();
    assert!(matches!(
        next(&mut quitting).await,
        Frame::Control(Control::Welcome { .. })
    ));
    assert!(matches!(
        next(&mut quitting).await,
        Frame::Control(Control::ShuttingDown(_))
    ));

    let (mut reopened, reopened_server) = connect(&terminal);
    reopened.send(hello()).await.unwrap();
    reopened
        .send(Frame::Control(Control::Attach {}))
        .await
        .unwrap();
    assert!(matches!(
        next(&mut reopened).await,
        Frame::Control(Control::Welcome { .. })
    ));
    let refused = next(&mut reopened).await;
    assert!(
        matches!(&refused, Frame::Control(Control::Error { message }) if message == ATTACH_WHILE_ENDING),
        "{refused:?}"
    );

    // What the refused window may still send changes nothing of the terminal (round 14,
    // finding 170).
    let size = {
        let inner = lock(&terminal.shared);
        (inner.rows, inner.cols)
    };
    reopened
        .send(Frame::Input(b"x".to_vec().into()))
        .await
        .unwrap();
    let resize = Control::Resize { cols: 82, rows: 25 };
    reopened.send(Frame::Control(resize)).await.unwrap();
    reopened
        .send(Frame::Control(Control::QueryPrograms))
        .await
        .unwrap();
    reopened
        .send(Frame::Control(Control::Attach {}))
        .await
        .unwrap();
    // A list is answered from a thread of its own (round 16, finding 188), so the two answers
    // may come in either order.
    let answers = [next(&mut reopened).await, next(&mut reopened).await];
    assert!(
        answers.iter().any(
            |frame| matches!(frame, Frame::Control(Control::Programs(programs)) if !programs.known)
        ),
        "{answers:?}"
    );
    assert!(
        answers.iter().any(|frame| matches!(frame, Frame::Control(Control::Error { message }) if message == ATTACH_WHILE_ENDING)),
        "{answers:?}"
    );

    late.send(b"late".to_vec()).unwrap();
    drop(late);
    assert!(matches!(
        next(&mut quitting).await,
        Frame::Control(Control::Finished {
            output_read_to_end: true
        })
    ));
    quit_server.await.unwrap();
    assert!(recorded(&lock(&terminal.shared).record).ends_with(b"late"));
    {
        let inner = lock(&terminal.shared);
        assert_eq!((inner.rows, inner.cols), size, "the size stayed");
        assert!(
            !inner
                .record
                .steps
                .iter()
                .any(|step| matches!(step, Step::Resize { .. })),
            "the record has no size change"
        );
    }
    // The reopened window got nothing more.
    let after = tokio::time::timeout(Duration::from_millis(200), reopened.next()).await;
    assert!(after.is_err(), "{after:?}");
    drop(reopened);
    reopened_server.await.unwrap();
    output.join().unwrap();
}

/// The end is taken before what runs is listed, as the server reads the request: from then on
/// no window attaches, and no size and no key reaches the terminal, while the request lists
/// what runs; a later request waits for that list (round 15 of the PR #64 review, finding 177).
#[test]
fn once_the_end_is_taken_no_window_attaches_while_what_runs_is_listed() {
    let (terminal, keys, _seen) = terminal();
    let taken = terminal.take_end();
    assert!(
        terminal.attach().is_none(),
        "a window attached once the end was taken"
    );
    terminal.resize(30, 100).unwrap();
    terminal.input(b"x");
    {
        let inner = lock(&terminal.shared);
        assert_eq!((inner.rows, inner.cols), (24, 80), "the size changed");
        assert!(inner.subscribers.is_empty(), "a window is attached");
    }
    let later = terminal.take_end();
    let ending = taken.list_with(|_| Some(Vec::new()));
    assert!(terminal.attach().is_none());
    let later = later.list_with(|_| panic!("a later request lists nothing"));
    assert!(ending.programs.known && later.programs.known);
    assert!(ending.finish());
    assert!(later.finish());
    assert!(keys.try_recv().is_err(), "a key reached the shell");
}

/// A `Shutdown` sent behind a list that takes a while is read when it comes, through the
/// server: the end is taken at once, so no window attaches while the list runs, and the
/// request is answered although the list is not (round 16 of the PR #64 review, findings 188
/// and 190).
#[tokio::test]
async fn a_shutdown_behind_a_slow_list_takes_the_end_when_it_comes() {
    use futures_util::{SinkExt, StreamExt};
    use timo_ipc::{Control, Frame, FrameCodec, PROTOCOL_VERSION};
    use tokio_util::codec::Framed;

    let (mut terminal, _keys, _seen) = terminal();
    terminal.list_pause = Duration::from_secs(2);
    let terminal = Arc::new(terminal);
    let (client, core) = tokio::io::duplex(64 * 1024);
    let stop = Arc::new(tokio::sync::Notify::new());
    let server = tokio::spawn(crate::server::handle(
        Box::new(core),
        Arc::clone(&terminal),
        Arc::clone(&stop),
        crate::server::attached(),
    ));
    let mut conn = Framed::new(client, FrameCodec::new());
    let hello = Control::Hello {
        protocol: PROTOCOL_VERSION,
        client: "test".into(),
    };
    conn.send(Frame::Control(hello)).await.unwrap();
    conn.send(Frame::Control(Control::QueryPrograms))
        .await
        .unwrap();
    conn.send(Frame::Control(Control::Shutdown)).await.unwrap();

    let sent = std::time::Instant::now();
    while lock(&terminal.shared).quit.is_none() {
        assert!(
            sent.elapsed() < Duration::from_secs(1),
            "the end was not taken while the list ran"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        terminal.attach().is_none(),
        "a window attached while the list ran"
    );

    let mut told = Vec::new();
    while let Some(Ok(frame)) = conn.next().await {
        if let Frame::Control(control) = frame {
            told.push(control);
        }
    }
    server.await.unwrap();
    assert!(
        told.iter()
            .any(|control| matches!(control, Control::ShuttingDown(_))),
        "{told:?}"
    );
    assert!(
        told.iter()
            .any(|control| matches!(control, Control::Finished { .. })),
        "{told:?}"
    );
}

/// What an end takes is listed, and ended, with the job of the terminal it was taken from
/// (round 16 of the PR #64 review, finding 195).
#[test]
fn an_end_is_listed_with_the_job_of_its_own_terminal() {
    let (own, _own_keys, _own_seen) = terminal();
    let (other, _other_keys, _other_seen) = terminal();
    let taken = own.take_end();
    let ending = taken.list_with_job(|job, _| {
        assert!(std::ptr::eq(job, &*own.job), "not its own job");
        assert!(!std::ptr::eq(job, &*other.job), "another terminal's job");
        Some(Vec::new())
    });
    assert!(ending.finish());
}

/// One list at a time for each connection: a list asked for while the last is being made is
/// answered unknown at once, but after the one before it; once that one is made, the next is
/// made again (round 17 of the PR #64 review, finding 205).
#[tokio::test]
async fn a_connection_gets_one_list_at_a_time_in_turn() {
    use futures_util::{SinkExt, StreamExt};
    use timo_ipc::{Control, Frame, FrameCodec, PROTOCOL_VERSION};
    use tokio_util::codec::Framed;

    let (mut terminal, _keys, _seen) = terminal();
    terminal.list_pause = Duration::from_millis(400);
    let terminal = Arc::new(terminal);
    let made = || {
        terminal
            .lists_made
            .load(std::sync::atomic::Ordering::SeqCst)
    };
    let (client, core) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(crate::server::handle(
        Box::new(core),
        Arc::clone(&terminal),
        Arc::new(tokio::sync::Notify::new()),
        crate::server::attached(),
    ));
    let mut conn = Framed::new(client, FrameCodec::new());
    let hello = Control::Hello {
        protocol: PROTOCOL_VERSION,
        client: "test".into(),
    };
    conn.send(Frame::Control(hello)).await.unwrap();
    async fn lists(
        conn: &mut Framed<tokio::io::DuplexStream, FrameCodec>,
        count: usize,
    ) -> Vec<timo_ipc::Programs> {
        let mut got = Vec::new();
        while got.len() < count {
            let frame = tokio::time::timeout(Duration::from_secs(5), conn.next())
                .await
                .expect("an answer in time");
            if let Some(Ok(Frame::Control(Control::Programs(programs)))) = frame {
                got.push(programs);
            }
        }
        got
    }

    let start = std::time::Instant::now();
    for _ in 0..2 {
        conn.send(Frame::Control(Control::QueryPrograms))
            .await
            .unwrap();
    }
    let answers = lists(&mut conn, 2).await;
    assert!(
        start.elapsed() >= Duration::from_millis(400),
        "the second came before the first was made"
    );
    assert_eq!(made(), 1, "one list made for two requests");
    assert!(!answers[1].known, "asked while it was made: {answers:?}");

    conn.send(Frame::Control(Control::QueryPrograms))
        .await
        .unwrap();
    lists(&mut conn, 1).await;
    assert_eq!(made(), 2, "made again once the last was made");
    drop(conn);
    server.await.unwrap();
}

type Window = tokio_util::codec::Framed<tokio::io::DuplexStream, timo_ipc::FrameCodec>;

/// How long a test waits for the terminal or a window: a change that stops one fails within it
/// (round 20 of the PR #64 review, finding 228).
const STEP: Duration = Duration::from_secs(10);

/// Waits for `future` within `STEP`: a change that stops it fails here, not by hanging the run
/// (round 21 of the PR #64 review, finding 238). Past `STEP` it ends the test run too: a task
/// left on a thread of its own (`spawn_blocking`) cannot be stopped, and the test's runtime
/// waits for it when it is dropped, so a failure only told ended the run when that task ended,
/// if ever (round 22, finding 246). Told on the run's own error output: what a test prints is
/// shown only once the test ended.
async fn in_time<T>(what: &str, future: impl std::future::Future<Output = T>) -> T {
    if let Ok(value) = tokio::time::timeout(STEP, future).await {
        return value;
    }
    let told = format!("{what} did not finish within {STEP:?}: the test run ends here\n");
    let _ = std::io::Write::write_all(&mut std::io::stderr(), told.as_bytes());
    std::process::exit(101)
}

/// A window connected to `terminal` through the server, which said hello and asked to attach.
async fn window(
    terminal: &Arc<Terminal>,
    attached: &crate::server::Attached,
) -> (Window, tokio::task::JoinHandle<()>) {
    use futures_util::SinkExt;
    use timo_ipc::{Control, Frame, FrameCodec, PROTOCOL_VERSION};

    let (client, core) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(crate::server::handle(
        Box::new(core),
        Arc::clone(terminal),
        Arc::new(tokio::sync::Notify::new()),
        Arc::clone(attached),
    ));
    let mut conn = tokio_util::codec::Framed::new(client, FrameCodec::new());
    let hello = Control::Hello {
        protocol: PROTOCOL_VERSION,
        client: "test".into(),
    };
    conn.send(Frame::Control(hello)).await.unwrap();
    conn.send(Frame::Control(Control::Attach {})).await.unwrap();
    (conn, server)
}

/// Reads a window until `last`, within `STEP`: what it was told, and its output.
async fn read_until(
    conn: &mut Window,
    last: timo_ipc::Control,
) -> (Vec<timo_ipc::Control>, Vec<u8>) {
    use futures_util::StreamExt;
    use timo_ipc::Frame;

    let (mut told, mut bytes) = (Vec::new(), Vec::new());
    let read = async {
        loop {
            match conn.next().await {
                Some(Ok(Frame::Output(output))) => bytes.extend_from_slice(&output),
                Some(Ok(Frame::Control(control))) => {
                    let done = control == last;
                    told.push(control);
                    if done {
                        return;
                    }
                }
                other => panic!("ended after {told:?}: {other:?}"),
            }
        }
    };
    tokio::time::timeout(STEP, read)
        .await
        .unwrap_or_else(|_| panic!("{last:?} did not come"));
    (told, bytes)
}

fn has(bytes: &[u8], piece: &[u8]) -> bool {
    bytes.windows(piece.len()).any(|window| window == piece)
}

/// Takes the end, then the shell writes `after` and its output ends, and the end lets go of the
/// clients: output written after the end was taken.
async fn end_then_write(
    terminal: &Arc<Terminal>,
    late: mpsc::Sender<Vec<u8>>,
    output: thread::JoinHandle<bool>,
    after: &'static [u8],
) {
    let ending = Arc::clone(terminal);
    let end = tokio::task::spawn_blocking(move || {
        let end = ending.begin_end_with(|_| Some(Vec::new()));
        late.send(after.to_vec()).unwrap();
        drop(late);
        assert!(output.join().unwrap());
        assert!(end.finish());
        ending.close_clients();
    });
    in_time("the end, with the output thread", end)
        .await
        .unwrap();
}

/// Whether the count of windows the end waits for stays above 0 for 100 ms.
async fn still_waited_for(count: &mut tokio::sync::watch::Receiver<usize>) -> bool {
    tokio::time::timeout(
        Duration::from_millis(100),
        count.wait_for(|count| *count == 0),
    )
    .await
    .is_err()
}

/// A window that asks to attach as the end comes is waited for, and gets the output the shell
/// wrote after the end was taken. The terminal attaches it and stops before `attach` returns;
/// meanwhile the end is taken, the shell writes, and the end lets go of the clients. Counted
/// only once `attach` returned, the window was not waited for, and got 65,536 of 1,048,589
/// bytes (round 18 of the PR #64 review, finding 207). The attach is held by a gate, not timed
/// with sleeps (round 19, finding 223), and the output comes only once the end was taken
/// (finding 221). Each wait has a limit (round 20, finding 228; round 21, finding 238).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_attached_as_the_end_comes_is_waited_for() {
    use timo_ipc::Control;

    let (mut terminal, _keys, _seen) = terminal();
    let (attached_now, is_attached) = std::sync::mpsc::channel();
    let (go_on, go) = std::sync::mpsc::channel();
    terminal.attach_gate = Some((attached_now, Mutex::new(go)));
    let terminal = Arc::new(terminal);
    let shared = Arc::clone(&terminal.shared);
    let (late, reader) = mpsc::channel();
    let output = thread::spawn(move || read_output(&mut Later::new(reader), &shared, 0));
    let attached = crate::server::attached();
    let (mut conn, server) = window(&terminal, &attached).await;
    tokio::task::spawn_blocking(move || is_attached.recv_timeout(STEP))
        .await
        .unwrap()
        .expect("the terminal did not attach the window in time");

    // The terminal attached the window, and `attach` has not returned yet.
    end_then_write(&terminal, late, output, b"timo-after-end-221\r\n").await;
    let mut count = attached.subscribe();
    assert!(
        still_waited_for(&mut count).await,
        "the end did not wait for the window"
    );

    go_on.send(()).unwrap();
    let (told, bytes) = read_until(&mut conn, Control::Ended).await;
    assert!(told.contains(&Control::Live), "{told:?}");
    assert!(
        has(&bytes, b"timo-after-end-221"),
        "the output after the end is missing: {:?}",
        String::from_utf8_lossy(&bytes)
    );
    drop(conn);
    tokio::time::timeout(Duration::from_secs(5), count.wait_for(|count| *count == 0))
        .await
        .expect("let go of once the window closed")
        .unwrap();
    in_time("the server", server).await.unwrap();
}

/// Two windows live before the end both get the output the shell wrote after the end was
/// taken, before `Ended`; the end waits for the slow one once the fast one closed (round 20 of
/// the PR #64 review, finding 231: the test above has one window, and the end-to-end test of
/// two windows cannot tell output written after the end was taken). Each wait has a limit
/// (round 21, finding 238).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_windows_get_the_output_written_after_the_end() {
    use timo_ipc::Control;

    let (terminal, _keys, _seen) = terminal();
    let terminal = Arc::new(terminal);
    let shared = Arc::clone(&terminal.shared);
    let (late, reader) = mpsc::channel();
    let output = thread::spawn(move || read_output(&mut Later::new(reader), &shared, 0));
    let attached = crate::server::attached();
    let (mut fast, fast_server) = window(&terminal, &attached).await;
    let (mut slow, slow_server) = window(&terminal, &attached).await;
    read_until(&mut fast, Control::Live).await;
    read_until(&mut slow, Control::Live).await;

    end_then_write(&terminal, late, output, b"timo-after-end-231\r\n").await;
    let (_, bytes) = read_until(&mut fast, Control::Ended).await;
    assert!(has(&bytes, b"timo-after-end-231"), "the fast window");
    drop(fast);
    in_time("the fast window's server", fast_server)
        .await
        .unwrap();
    let mut count = attached.subscribe();
    assert!(
        still_waited_for(&mut count).await,
        "the end did not wait for the slow window"
    );

    let (_, bytes) = read_until(&mut slow, Control::Ended).await;
    assert!(has(&bytes, b"timo-after-end-231"), "the slow window");
    drop(slow);
    tokio::time::timeout(Duration::from_secs(5), count.wait_for(|count| *count == 0))
        .await
        .expect("let go of once the slow window closed")
        .unwrap();
    in_time("the slow window's server", slow_server)
        .await
        .unwrap();
}
