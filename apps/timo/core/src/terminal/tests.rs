//! Tests of the terminal with stand-ins for the PTY, the reads, the shell's process and end.
//! The pids of stand-in programs are odd: Windows gives only multiples of four, so no real
//! process has them.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::session::{ShellChild, start_with_spawner};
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

    fn spawn(&self, _command: CommandBuilder) -> io::Result<ShellChild> {
        Err(io::Error::other("no console here"))
    }
}

impl Drop for FakePty {
    fn drop(&mut self) {
        self.0.closed.store(true, Ordering::SeqCst);
    }
}

/// A session with no process, whose output was all read: what goes to its shell comes out of
/// the receiver.
fn session(seen: &PtySeen) -> (Session, mpsc::Receiver<Vec<u8>>) {
    let (input, keys) = mpsc::channel();
    let drained = Arc::new(Drained::default());
    drained.set();
    let session = Session {
        pty: Box::new(FakePty(seen.clone())),
        input,
        process: Process::none(),
        shell: None,
        drained,
    };
    (session, keys)
}

/// A terminal with a session of no process, whose restarts fail.
fn terminal() -> (Terminal, mpsc::Receiver<Vec<u8>>, PtySeen) {
    let seen = PtySeen::default();
    let (session, keys) = session(&seen);
    let mut inner = Inner::new(24, 80);
    inner.session = Some(session);
    let terminal = Terminal {
        shared: Arc::new(Mutex::new(inner)),
        command: Arc::new(|| CommandBuilder::new("timo-test-no-such-shell")),
        counter: None,
    };
    (terminal, keys, seen)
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

#[test]
fn the_end_comes_after_the_last_output_however_late_it_is() {
    let (terminal, _keys, _) = terminal();
    let mut live = terminal.attach().events;
    let shared = Arc::clone(&terminal.shared);
    let drained = Arc::new(Drained::default());
    let (late, reader) = mpsc::channel();
    let output = {
        let (shared, drained) = (Arc::clone(&shared), Arc::clone(&drained));
        thread::spawn(move || {
            read_output(&mut Later(reader), &shared, 0);
            drained.set();
        })
    };
    late.send(b"first\r\n".to_vec()).unwrap();
    let wait = {
        let (shared, drained) = (Arc::clone(&shared), Arc::clone(&drained));
        thread::spawn(move || shell_ended(&shared, 0, Ok(Some(7)), &drained, || Some(0)))
    };
    // The shell has ended, but the terminal still has output to give: no end yet, no new
    // shell, and what runs is not known.
    thread::sleep(Duration::from_millis(1500));
    {
        let inner = lock(&shared);
        // The console was closed, since nothing the shell left is attached to it.
        assert!(inner.session.is_none());
        assert!(inner.ended.is_none());
        assert!(inner.may_restart().is_err());
        assert!(matches!(inner.root(), Root::Unknown));
    }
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
    assert!(lock(&shared).may_restart().unwrap());
}

#[test]
fn what_the_shell_left_keeps_the_terminal_its_keys_and_its_size() {
    let (terminal, keys, seen) = terminal();
    let shared = Arc::clone(&terminal.shared);
    let drained = Arc::new(Drained::default());
    let gone = Arc::new(AtomicBool::new(false));
    let wait = {
        let (shared, drained, gone) =
            (Arc::clone(&shared), Arc::clone(&drained), Arc::clone(&gone));
        thread::spawn(move || {
            shell_ended(&shared, 0, Ok(Some(0)), &drained, || {
                Some(usize::from(!gone.load(Ordering::SeqCst)))
            });
        })
    };
    assert!(eventually(|| lock(&shared).left));
    // A program the shell left still runs: the terminal is kept for it.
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
    // Then it ends, and so does its output: the terminal closes and the end is told.
    gone.store(true, Ordering::SeqCst);
    drained.set();
    wait.join().unwrap();
    assert!(seen.closed.load(Ordering::SeqCst));
    assert_eq!(lock(&shared).ended, Some(Some(0)));
}

#[test]
fn a_console_whose_programs_cannot_be_read_stays_open_and_this_is_told_once() {
    use std::sync::atomic::AtomicUsize;

    let (terminal, _keys, seen) = terminal();
    let mut live = terminal.attach().events;
    let drained = Drained::default();
    drained.set();
    let asked = AtomicUsize::new(0);
    shell_ended(&terminal.shared, 0, Ok(Some(0)), &drained, || {
        let n = asked.fetch_add(1, Ordering::SeqCst);
        assert!(
            !seen.closed.load(Ordering::SeqCst),
            "closed while not known"
        );
        (n >= 3).then_some(0)
    });
    let problems = events(&mut live)
        .into_iter()
        .filter(|event| matches!(event, Event::Problem(_)))
        .count();
    assert_eq!(problems, 1);
    assert!(seen.closed.load(Ordering::SeqCst));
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
        || Some(0),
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
    shell_ended(&terminal.shared, 0, Ok(None), &drained, || Some(0));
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
    let ending = terminal.begin_end_with(|_, _| {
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
    ending.finish();
    assert!(
        seen.closed.load(Ordering::SeqCst),
        "finish closes the console"
    );
}

#[test]
fn what_runs_is_said_unknown_when_it_cannot_be_listed_and_the_end_goes_on() {
    let (terminal, _keys, seen) = terminal();
    let ending = terminal.begin_end_with(|_, _| None);
    assert!(!ending.programs.known);
    ending.finish();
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
            terminal.begin_end_with(|_, _| {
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
        thread::spawn(move || {
            terminal.begin_end_with(|_, _| panic!("a later request lists nothing"))
        })
    };
    thread::sleep(Duration::from_millis(100));
    assert!(!second.is_finished(), "it waits for the list");
    listing.send(()).unwrap();
    let first = first.join().unwrap();
    let second = second.join().unwrap();
    assert_eq!(second.programs, first.programs);

    let (finished, waited) = mpsc::channel();
    let later = thread::spawn(move || {
        second.finish();
        finished.send(()).unwrap();
    });
    assert!(waited.recv_timeout(Duration::from_millis(300)).is_err());
    first.finish();
    assert!(waited.recv_timeout(Duration::from_secs(3)).is_ok());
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
    let ending = terminal.begin_end_with(|_, _| Some(Vec::new()));
    // The person agreed. The shell writes its last line, and half a character, before the
    // end closes the terminal and its output ends.
    late.send(b"last\r\n\xed\x80".to_vec()).unwrap();
    drop(late);
    assert!(output.join().unwrap());
    let later = terminal.attach();
    ending.finish();
    let all = b"before\r\nlast\r\n\xed\x80";
    assert_eq!(output_of(&events(&mut live)), all);
    assert_eq!(recorded(&later.record), all);
}

#[test]
fn once_the_end_is_taken_the_shell_that_ends_is_left_to_it() {
    let (terminal, _keys, _) = terminal();
    let mut live = terminal.attach().events;
    let ending = terminal.begin_end_with(|_, _| Some(Vec::new()));
    let drained = Drained::default();
    drained.set();
    // The wait thread of the shell being ended neither waits for what is attached to its
    // console nor tells that the shell ended.
    shell_ended(&terminal.shared, 0, Ok(Some(1)), &drained, || {
        panic!("not asked")
    });
    shell_ended(
        &terminal.shared,
        0,
        Err(io::Error::other("no answer")),
        &drained,
        || panic!("not asked"),
    );
    ending.finish();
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
            terminal.begin_end_with(|_, _| {
                listing.send(()).unwrap();
                panic!("stopped while it listed")
            })
        })
    };
    listed.recv().unwrap();
    assert!(first.join().is_err());
    let later = terminal.begin_end_with(|_, _| panic!("a later request lists nothing"));
    assert!(!later.programs.known);
    let (finished, waited) = mpsc::channel();
    thread::spawn(move || {
        later.finish();
        finished.send(()).unwrap();
    });
    assert!(
        waited.recv_timeout(Duration::from_secs(3)).is_ok(),
        "the later request does not wait for an end that will not come"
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
