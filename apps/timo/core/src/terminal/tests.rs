//! Tests of the terminal with stand-ins for the console, the reads, the shell's process and
//! end. The pids of stand-in programs are odd: Windows gives only multiples of four, so no
//! real process has them.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use timo_ipc::ProgramInfo;

use super::session::{Process, start_with_spawner};
use super::*;
use crate::restore::Step;

/// Reads what the test gives it, one answer per read; then no more output.
struct Reads(VecDeque<io::Result<Vec<u8>>>);

impl Reads {
    fn new(reads: impl IntoIterator<Item = io::Result<&'static [u8]>>) -> Self {
        Self(reads.into_iter().map(|r| r.map(<[u8]>::to_vec)).collect())
    }
}

impl Read for Reads {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.pop_front() {
            None => Ok(0),
            Some(Ok(bytes)) => {
                buf[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            Some(Err(e)) => Err(e),
        }
    }
}

/// Reads what a sender sends, when it sends it; no more output once the sender is gone.
struct Later(mpsc::Receiver<Vec<u8>>);

impl Read for Later {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.recv() {
            Ok(bytes) => {
                buf[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            Err(_) => Ok(0),
        }
    }
}

/// What the test sees of its stand-in PTY.
#[derive(Default, Clone)]
struct PtySeen {
    /// While set, sizes are refused.
    refuse: Arc<AtomicBool>,
    sizes: Arc<Mutex<Vec<(u16, u16)>>>,
    closed: Arc<AtomicBool>,
}

struct FakePty(PtySeen);

impl session::Pty for FakePty {
    fn resize(&self, rows: u16, cols: u16) -> io::Result<()> {
        if self.0.refuse.load(Ordering::SeqCst) {
            return Err(io::Error::other("refused"));
        }
        lock(&self.0.sizes).push((rows, cols));
        Ok(())
    }
}

impl Drop for FakePty {
    fn drop(&mut self) {
        self.0.closed.store(true, Ordering::SeqCst);
    }
}

/// A session with no process, whose output ends when `drained` is set: what goes to its shell
/// comes out of the receiver.
fn session_with(seen: &PtySeen, drained: Arc<Drained>) -> (Session, mpsc::Receiver<Vec<u8>>) {
    let (input, keys) = mpsc::channel();
    let session = Session {
        pty: Box::new(FakePty(seen.clone())),
        input,
        process: Process::none(),
        drained,
    };
    (session, keys)
}

/// A terminal with a session of no process, whose restarts fail; an empty job of its own.
fn terminal_with(drained: Arc<Drained>) -> (Terminal, mpsc::Receiver<Vec<u8>>, PtySeen) {
    let seen = PtySeen::default();
    let (session, keys) = session_with(&seen, drained);
    let mut inner = Inner::new(24, 80);
    inner.session = Some(session);
    let terminal = Terminal {
        shared: Arc::new(Mutex::new(inner)),
        command: Arc::new(|| Command::new("timo-test-no-such-shell")),
        job: Arc::new(Job::new().unwrap()),
    };
    (terminal, keys, seen)
}

/// `terminal_with` a session whose output was all read.
fn terminal() -> (Terminal, mpsc::Receiver<Vec<u8>>, PtySeen) {
    let drained = Arc::new(Drained::default());
    drained.set();
    terminal_with(drained)
}

/// A terminal whose shell ended with code 0 and all its output.
fn ended_terminal() -> Terminal {
    let (terminal, _keys, _) = terminal();
    {
        let mut inner = lock(&terminal.shared);
        inner.session = None;
        inner.shell_exited(Some(0));
    }
    terminal
}

fn found(pid: u32, descendant: bool) -> Found {
    Found {
        program: ProgramInfo {
            pid,
            name: format!("p{pid}"),
            start_time: 1,
        },
        descendant,
    }
}

fn events(receiver: &mut UnboundedReceiver<Event>) -> Vec<Event> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event);
    }
    events
}

fn output_of(events: &[Event]) -> Vec<u8> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Output(bytes) => Some(bytes.to_vec()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .concat()
}

fn recorded(record: &Record) -> Vec<u8> {
    record
        .steps
        .iter()
        .filter_map(|step| match step {
            Step::Output(bytes) => Some(bytes.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .concat()
}

/// Waits up to three seconds for `done`.
fn eventually(done: impl Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !done() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    true
}

#[test]
fn an_interrupted_read_is_tried_again_and_every_window_and_the_record_get_what_follows() {
    let (terminal, _keys, _) = terminal();
    let mut first = terminal.attach().events;
    let mut second = terminal.attach().events;
    let mut reads = Reads::new([
        Err(io::Error::from(io::ErrorKind::Interrupted)),
        Ok(&b"line\r\n"[..]),
    ]);
    read_output(&mut reads, &terminal.shared, 0);
    for events in [events(&mut first), events(&mut second)] {
        assert_eq!(events, [Event::Output(Bytes::from_static(b"line\r\n"))]);
    }
    let inner = lock(&terminal.shared);
    assert_eq!(recorded(&inner.record), b"line\r\n");
    assert!(inner.problems.is_empty());
}

#[test]
fn a_read_that_fails_is_told_and_what_came_before_it_stays() {
    let (terminal, _keys, _) = terminal();
    let mut live = terminal.attach().events;
    let mut reads = Reads::new([
        Ok(&b"before \xe4\xb8"[..]),
        Err(io::Error::other("broken")),
        Ok(&b"never read"[..]),
    ]);
    read_output(&mut reads, &terminal.shared, 0);
    let events = events(&mut live);
    assert_eq!(output_of(&events), b"before \xe4\xb8");
    assert!(
        matches!(events.last(), Some(Event::Problem(message)) if message.contains("broken")),
        "{events:?}"
    );
    // A window that attaches later reads the same and is told the same.
    let later = terminal.attach();
    assert_eq!(recorded(&later.record), b"before \xe4\xb8");
    assert_eq!(later.problems.len(), 1);
    // Not ended: no new shell may start.
    assert!(!lock(&terminal.shared).may_restart().unwrap());
}

#[test]
fn a_character_cut_by_the_end_of_the_output_goes_on_once() {
    let (terminal, _keys, _) = terminal();
    let mut live = terminal.attach().events;
    let mut reads = Reads::new([Ok(&b"ok\xe4\xb8"[..]), Ok(&b"\xf5!"[..])]);
    read_output(&mut reads, &terminal.shared, 0);
    assert_eq!(output_of(&events(&mut live)), b"ok\xe4\xb8\xf5!");
    let mut reads = Reads::new([Ok(&b"z\xf0\x9f"[..])]);
    read_output(&mut reads, &terminal.shared, 0);
    assert_eq!(output_of(&events(&mut live)), b"z\xf0\x9f");
    assert_eq!(
        recorded(&lock(&terminal.shared).record),
        b"ok\xe4\xb8\xf5!z\xf0\x9f"
    );
}

/// Starts the output thread of a stand-in session: it reads what `late` sends, and sets
/// `drained` once `late` is gone.
fn output_thread(
    shared: &Arc<Mutex<Inner>>,
    drained: &Arc<Drained>,
) -> (mpsc::Sender<Vec<u8>>, thread::JoinHandle<()>) {
    let (late, reader) = mpsc::channel();
    let (shared, drained) = (Arc::clone(shared), Arc::clone(drained));
    let output = thread::spawn(move || {
        if read_output(&mut Later(reader), &shared, 0) {
            drained.set();
        } else {
            drained.set_failed();
        }
    });
    (late, output)
}

#[test]
fn the_end_comes_after_the_last_output_however_late_it_is() {
    let drained = Arc::new(Drained::default());
    let (terminal, _keys, seen) = terminal_with(Arc::clone(&drained));
    let mut live = terminal.attach().events;
    let shared = Arc::clone(&terminal.shared);
    let (late, output) = output_thread(&shared, &drained);
    late.send(b"first\r\n".to_vec()).unwrap();
    let wait = {
        let (shared, drained) = (Arc::clone(&shared), Arc::clone(&drained));
        thread::spawn(move || shell_ended(&shared, 0, Ok(Some(7)), &drained))
    };
    // The shell has ended, but its console still gives output: no end yet, no new shell, and
    // the console is kept.
    assert!(eventually(|| lock(&shared).left));
    thread::sleep(Duration::from_millis(300));
    {
        let inner = lock(&shared);
        assert!(inner.session.is_some());
        assert!(inner.ended.is_none());
        assert!(inner.may_restart().is_err());
    }
    assert!(!seen.closed.load(Ordering::SeqCst));
    assert!(
        !events(&mut live)
            .iter()
            .any(|event| matches!(event, Event::ShellExited(_)))
    );
    late.send(b"last\r\n".to_vec()).unwrap();
    drop(late);
    output.join().unwrap();
    wait.join().unwrap();
    let events = events(&mut live);
    assert_eq!(
        events,
        [
            Event::Output(Bytes::from_static(b"last\r\n")),
            Event::ShellExited(Some(7))
        ]
    );
    let later = terminal.attach();
    assert_eq!(recorded(&later.record), b"first\r\nlast\r\n");
    assert_eq!(later.record.steps.last(), Some(&Step::Exited(Some(7))));
    assert!(
        seen.closed.load(Ordering::SeqCst),
        "its handle is let go of"
    );
    assert!(lock(&shared).may_restart().unwrap());
}

#[test]
fn what_the_shell_left_keeps_the_terminal_its_keys_and_its_size() {
    let drained = Arc::new(Drained::default());
    let (terminal, keys, seen) = terminal_with(Arc::clone(&drained));
    let shared = Arc::clone(&terminal.shared);
    let wait = {
        let (shared, drained) = (Arc::clone(&shared), Arc::clone(&drained));
        thread::spawn(move || shell_ended(&shared, 0, Ok(Some(0)), &drained))
    };
    assert!(eventually(|| lock(&shared).left));
    // A program the shell left is still attached: the terminal is kept for it.
    terminal.resize(30, 100).unwrap();
    assert_eq!(*lock(&seen.sizes), [(30, 100)], "the size reaches it");
    terminal.input(b"k");
    assert_eq!(keys.recv_timeout(Duration::from_secs(1)).unwrap(), b"k");
    assert!(
        !seen.closed.load(Ordering::SeqCst),
        "its terminal stays open"
    );
    {
        let inner = lock(&shared);
        let refused = inner.may_restart().unwrap_err().to_string();
        assert!(refused.contains("left"), "{refused}");
    }
    // Then it leaves, Windows closes the console, and its output ends: the end is told.
    drained.set();
    wait.join().unwrap();
    assert!(seen.closed.load(Ordering::SeqCst));
    assert_eq!(lock(&shared).ended, Some(Some(0)));
}

#[test]
fn an_output_that_cannot_be_read_keeps_the_console_and_this_is_told() {
    let drained = Arc::new(Drained::default());
    drained.set_failed();
    let (terminal, keys, seen) = terminal_with(drained);
    let mut live = terminal.attach().events;
    let drained = Arc::clone(&lock(&terminal.shared).session.as_ref().unwrap().drained);
    shell_ended(&terminal.shared, 0, Ok(Some(0)), &drained);
    let events = events(&mut live);
    assert!(
        matches!(&events[..], [Event::Problem(message)] if message.contains("cannot be found out")),
        "{events:?}"
    );
    // The console is kept, and so are its keys: what the shell left may still run in it.
    assert!(!seen.closed.load(Ordering::SeqCst));
    terminal.input(b"k");
    assert_eq!(keys.try_recv().unwrap(), b"k");
    let inner = lock(&terminal.shared);
    assert!(inner.left && inner.ended.is_none());
    assert!(inner.may_restart().is_err());
}

#[test]
fn an_end_taken_while_the_shell_that_ended_waits_for_its_output_gets_the_last_of_it() {
    let drained = Arc::new(Drained::default());
    let (terminal, _keys, seen) = terminal_with(Arc::clone(&drained));
    let mut live = terminal.attach().events;
    let shared = Arc::clone(&terminal.shared);
    let (late, output) = output_thread(&shared, &drained);
    let wait = {
        let (shared, drained) = (Arc::clone(&shared), Arc::clone(&drained));
        thread::spawn(move || shell_ended(&shared, 0, Ok(Some(0)), &drained))
    };
    assert!(eventually(|| lock(&shared).left));
    // Timo is quit while what the shell left still writes: the end takes the console.
    let ending = terminal.begin_end_with(|session| {
        assert!(session.is_some(), "the console is the end's to close");
        Some(Vec::new())
    });
    assert_eq!(
        terminal.running_programs(),
        unknown(),
        "once an end is taken, what runs is not known here"
    );
    late.send(b"last\r\n".to_vec()).unwrap();
    // Closing the console ends its output; the stand-in's output ends when the sender goes.
    let closer = {
        let seen = seen.clone();
        thread::spawn(move || {
            while !seen.closed.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(5));
            }
            drop(late);
        })
    };
    assert!(ending.finish(), "the output was read to its end");
    closer.join().unwrap();
    output.join().unwrap();
    wait.join().unwrap();
    terminal.close_clients();
    assert_eq!(
        events(&mut live),
        [Event::Output(Bytes::from_static(b"last\r\n"))],
        "the last output reached the client before it was let go of"
    );
    assert!(
        lock(&shared).ended.is_none(),
        "the end is not told as the shell's"
    );
}

#[test]
fn a_wait_that_fails_does_not_say_the_shell_ended() {
    let (terminal, keys, _) = terminal();
    let mut live = terminal.attach().events;
    let drained = Drained::default();
    drained.set();
    shell_ended(
        &terminal.shared,
        0,
        Err(io::Error::other("no answer")),
        &drained,
    );
    let events = events(&mut live);
    assert!(
        matches!(&events[..], [Event::Problem(message)] if message.contains("no answer")),
        "{events:?}"
    );
    let later = terminal.attach();
    assert!(!later.record.steps.contains(&Step::Exited(None)));
    assert_eq!(later.problems.len(), 1);
    // Kept as a shell that runs: keys reach it, and no new shell starts.
    terminal.input(b"x");
    assert_eq!(keys.try_recv().unwrap(), b"x");
    assert!(!terminal.restart().unwrap());
    assert!(lock(&terminal.shared).ended.is_none());
}

#[test]
fn an_end_the_os_confirmed_without_a_code_is_an_end() {
    let (terminal, _keys, _) = terminal();
    let mut live = terminal.attach().events;
    let drained = Drained::default();
    drained.set();
    shell_ended(&terminal.shared, 0, Ok(None), &drained);
    assert_eq!(events(&mut live), [Event::ShellExited(None)]);
    assert_eq!(
        terminal.attach().record.steps.last(),
        Some(&Step::Exited(None))
    );
    // The restart itself fails here: this terminal's command starts nothing.
    assert!(terminal.restart().is_err());
}

#[test]
fn a_failed_attempt_changes_nothing_that_a_later_one_shows() {
    let terminal = ended_terminal();
    let mut live = terminal.attach().events;
    assert!(terminal.restart().is_err());
    // A later attempt that started: it has a generation of its own.
    let later = {
        let mut inner = lock(&terminal.shared);
        assert_eq!(
            inner.generation, 0,
            "the failed attempt did not become current"
        );
        let next = inner.next_generation();
        inner.generation = next;
        inner.reset();
        next
    };
    assert_eq!(later, 2, "the failed attempt used generation 1");
    // The failed attempt's output thread reads late: half a character, then no more output.
    let mut late = Reads::new([Ok(&b"\xed\x80"[..])]);
    read_output(&mut late, &terminal.shared, 1);
    let mut reads = Reads::new([Ok("퀀Z".as_bytes())]);
    read_output(&mut reads, &terminal.shared, later);
    assert_eq!(output_of(&events(&mut live)), "퀀Z".as_bytes());
    assert_eq!(recorded(&lock(&terminal.shared).record), "퀀Z".as_bytes());
}

#[test]
fn a_thread_that_cannot_start_hands_back_what_it_was_given() {
    let refused = start_with_spawner(
        String::from("the shell"),
        |_| unreachable!(),
        |_| Err(io::Error::other("no thread")),
    );
    let (error, given) = refused.unwrap_err();
    assert_eq!(given, "the shell");
    assert!(error.to_string().contains("no thread"));

    let (sent, got) = mpsc::channel();
    let started = start_with_spawner(
        7,
        move |n| sent.send(n).unwrap(),
        |run| {
            thread::spawn(run);
            Ok(())
        },
    );
    assert!(started.is_ok());
    assert_eq!(got.recv_timeout(Duration::from_secs(3)).unwrap(), 7);
}

#[test]
fn the_shell_is_taken_before_what_runs_is_listed_and_nothing_comes_after_it() {
    let (terminal, keys, seen) = terminal();
    let shared = Arc::clone(&terminal.shared);
    let ending = terminal.begin_end_with(|_| {
        // Listed after the take: keys typed now and a restart reach no shell.
        terminal.input(b"typed");
        assert!(
            keys.try_recv().is_err(),
            "keys are dropped once the end is taken"
        );
        assert!(
            terminal.restart().is_err(),
            "no shell starts once the end is taken"
        );
        assert!(lock(&shared).session.is_none(), "the shell was taken first");
        Some(vec![found(7, true), found(9, false)])
    });
    let pids: Vec<u32> = ending.programs.programs.iter().map(|p| p.pid).collect();
    assert_eq!(pids, [7, 9]);
    assert!(ending.programs.known);
    assert!(!seen.closed.load(Ordering::SeqCst), "closed only by finish");
    let _ = ending.finish();
    assert!(
        seen.closed.load(Ordering::SeqCst),
        "finish closes the console"
    );
}

#[test]
fn what_runs_is_said_unknown_when_it_cannot_be_listed_and_the_end_goes_on() {
    let (terminal, _keys, seen) = terminal();
    let ending = terminal.begin_end_with(|_| None);
    assert!(!ending.programs.known);
    let _ = ending.finish();
    assert!(seen.closed.load(Ordering::SeqCst));
}

#[test]
fn once_an_end_is_taken_no_shell_starts_and_every_request_waits_for_it() {
    let terminal = Arc::new(ended_terminal());
    let steps = lock(&terminal.shared).record.steps.clone();
    let (listing, list) = mpsc::channel::<()>();
    let (later_came, later_waits) = mpsc::channel::<()>();
    let first = {
        let terminal = Arc::clone(&terminal);
        thread::spawn(move || {
            terminal.begin_end_with(|_| {
                // A later request comes while this one lists: it waits for the list.
                later_came.send(()).unwrap();
                list.recv().unwrap();
                Some(vec![found(7, true)])
            })
        })
    };
    later_waits.recv().unwrap();
    assert!(terminal.restart().is_err(), "no shell starts once taken");
    assert_eq!(
        lock(&terminal.shared).record.steps,
        steps,
        "nothing new recorded"
    );
    let second = {
        let terminal = Arc::clone(&terminal);
        thread::spawn(move || terminal.begin_end_with(|_| panic!("a later request lists nothing")))
    };
    thread::sleep(Duration::from_millis(100));
    assert!(!second.is_finished(), "it waits for the list");
    listing.send(()).unwrap();
    let first = first.join().unwrap();
    let second = second.join().unwrap();
    assert_eq!(second.programs, first.programs);

    let (finished, waited) = mpsc::channel();
    let later = thread::spawn(move || {
        let read = second.finish();
        finished.send(read).unwrap();
    });
    assert!(waited.recv_timeout(Duration::from_millis(300)).is_err());
    let read = first.finish();
    assert_eq!(
        waited.recv_timeout(Duration::from_secs(3)),
        Ok(read),
        "a later request waits for the first and gets what it found"
    );
    later.join().unwrap();
}

#[test]
fn what_the_terminal_writes_while_it_is_ended_reaches_every_window_and_the_record_once() {
    let (terminal, _keys, _) = terminal();
    let mut live = terminal.attach().events;
    let shared = Arc::clone(&terminal.shared);
    let (late, reader) = mpsc::channel();
    let output = {
        let shared = Arc::clone(&shared);
        thread::spawn(move || read_output(&mut Later(reader), &shared, 0))
    };
    late.send(b"before\r\n".to_vec()).unwrap();
    assert!(eventually(
        || recorded(&lock(&shared).record) == b"before\r\n"
    ));
    let ending = terminal.begin_end_with(|_| Some(Vec::new()));
    // The person agreed. The shell writes its last line, and half a character, before the
    // end closes the terminal and its output ends.
    late.send(b"last\r\n\xed\x80".to_vec()).unwrap();
    drop(late);
    assert!(output.join().unwrap());
    let later = terminal.attach();
    assert!(ending.finish(), "the output was read to its end");
    let all = b"before\r\nlast\r\n\xed\x80";
    assert_eq!(output_of(&events(&mut live)), all);
    assert_eq!(recorded(&later.record), all);
}

#[test]
fn once_the_end_is_taken_the_shell_that_ends_is_left_to_it() {
    let (terminal, _keys, _) = terminal();
    let mut live = terminal.attach().events;
    let ending = terminal.begin_end_with(|_| Some(Vec::new()));
    // Never set: the wait thread of the shell being ended does not wait for its output.
    let drained = Drained::default();
    // It neither waits for what is attached to its console nor tells that the shell ended.
    shell_ended(&terminal.shared, 0, Ok(Some(1)), &drained);
    shell_ended(
        &terminal.shared,
        0,
        Err(io::Error::other("no answer")),
        &drained,
    );
    let _ = ending.finish();
    assert!(events(&mut live).is_empty());
    let inner = lock(&terminal.shared);
    assert!(inner.ended.is_none() && inner.problems.is_empty());
}

#[test]
fn a_request_that_stops_while_it_lists_lets_the_later_ones_go_on() {
    let terminal = Arc::new(ended_terminal());
    let (listing, listed) = mpsc::channel::<()>();
    let first = {
        let terminal = Arc::clone(&terminal);
        thread::spawn(move || {
            terminal.begin_end_with(|_| {
                listing.send(()).unwrap();
                panic!("stopped while it listed")
            })
        })
    };
    listed.recv().unwrap();
    assert!(first.join().is_err());
    let later = terminal.begin_end_with(|_| panic!("a later request lists nothing"));
    assert!(!later.programs.known);
    let (finished, waited) = mpsc::channel();
    thread::spawn(move || {
        let read = later.finish();
        finished.send(read).unwrap();
    });
    assert_eq!(
        waited.recv_timeout(Duration::from_secs(3)),
        Ok(false),
        "the later request does not wait for an end that will not come, and does not say \
         that the output was read to its end"
    );
}

#[test]
fn a_size_the_pty_refuses_changes_nothing_and_is_tried_again() {
    let (terminal, _keys, seen) = terminal();
    let mut live = terminal.attach().events;
    seen.refuse.store(true, Ordering::SeqCst);
    assert!(terminal.resize(30, 100).is_err());
    assert!(events(&mut live).is_empty());
    assert_eq!(
        {
            let inner = lock(&terminal.shared);
            (inner.rows, inner.cols, inner.record.steps.len())
        },
        (24, 80, 0)
    );
    seen.refuse.store(false, Ordering::SeqCst);
    terminal.resize(30, 100).unwrap();
    assert_eq!(
        events(&mut live),
        [Event::Resized {
            rows: 30,
            cols: 100
        }]
    );
}

/// On a Windows that cannot release a console, no shell starts: what releases a console is
/// found before anything starts (round 10 of the PR #64 review, finding 130).
#[test]
fn a_windows_that_cannot_release_a_console_starts_no_shell() {
    let shared = Arc::new(Mutex::new(Inner::new(24, 80)));
    let job = Job::new().unwrap();
    let mut command = Command::new("cmd");
    command.args(["/d", "/c", "ping -n 30 127.0.0.1 >nul"]);
    let asked = AtomicBool::new(false);
    let started = session::spawn_session_with(
        || {
            asked.store(true, Ordering::SeqCst);
            Err(crate::conpty::unsupported())
        },
        &shared,
        0,
        24,
        80,
        &command,
        &job,
    );
    let error = match started {
        Ok(_) => panic!("a shell started on a Windows that cannot release its console"),
        Err(failed) => failed.close(),
    };
    assert!(asked.load(Ordering::SeqCst));
    assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{error}");
    assert_eq!(
        job.pids().unwrap(),
        Vec::<u32>::new(),
        "nothing started in the terminal's job"
    );
}

/// While a console is held, what is attached to it is found through it: a console the core
/// has not found yet makes what runs unknown, in a list and in an end; no console does not
/// (round 10 of the PR #64 review, finding 131).
#[test]
fn a_console_not_found_yet_makes_what_runs_unknown_and_no_console_does_not() {
    let (terminal, _keys, _) = terminal();
    assert_eq!(
        terminal.running_programs(),
        unknown(),
        "a console is held whose members cannot be found"
    );
    let ending = terminal.begin_end();
    assert_eq!(ending.programs, unknown());
    let _ = ending.finish();

    let ended = ended_terminal();
    assert_eq!(
        ended.running_programs(),
        Programs {
            known: true,
            programs: Vec::new(),
        },
        "no console is held, and the job is empty"
    );
}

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
    let mut live = terminal.attach().events;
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
    let mut live = terminal.attach().events;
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
