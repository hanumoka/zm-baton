//! Tests of the terminal with stand-ins for the PTY, the reads, the shell's process and end.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::session::{Still, start_with_spawner};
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

/// A session with no process: what goes to its shell comes out of the receiver.
fn session(seen: &PtySeen) -> (Session, mpsc::Receiver<Vec<u8>>) {
    let (input, keys) = mpsc::channel();
    let session = Session {
        pty: Box::new(FakePty(seen.clone())),
        input,
        process: Process::none(),
        shell: None,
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

/// Holding still that succeeds: `held` is set while the shell is held.
fn hold_with(held: &Arc<AtomicBool>) -> impl FnOnce(&Arc<Process>) -> io::Result<Still> {
    struct Release(Arc<AtomicBool>);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    let held = Arc::clone(held);
    move |_| {
        held.store(true, Ordering::SeqCst);
        Ok(Still::new(Release(held)))
    }
}

fn cannot_hold(_: &Arc<Process>) -> io::Result<Still> {
    Err(io::Error::other("cannot be held still"))
}

fn found(pid: u32, agreed: bool) -> Found {
    Found {
        program: ProgramInfo {
            pid,
            name: format!("p{pid}"),
            start_time: 1,
        },
        agreed,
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
        // Unix keeps the session until the output ends; Windows closed the console, since
        // nothing the shell left runs.
        assert_eq!(inner.session.is_some(), cfg!(unix));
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

#[cfg(windows)]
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

/// Unix: output that could not be read to its end says nothing of who still uses the
/// terminal. Once the shell ended, the PTY stays open (closing it would send a program the
/// shell left an end of input and hang it up), keys still reach it, and no new shell starts.
#[cfg(unix)]
#[test]
fn a_terminal_whose_output_failed_stays_open_after_the_shell_ended() {
    let (terminal, keys, _) = terminal();
    let mut live = terminal.attach().events;
    let drained = Drained::default();
    drained.set_failed();
    shell_ended(&terminal.shared, 0, Ok(Some(0)), &drained, || None);
    let events = events(&mut live);
    assert!(
        matches!(&events[..], [Event::Problem(message)]
            if message.contains("could not be read to its end")),
        "{events:?}"
    );
    assert!(
        !terminal
            .attach()
            .record
            .steps
            .contains(&Step::Exited(Some(0)))
    );
    assert!(
        lock(&terminal.shared).session.is_some(),
        "the PTY stays open"
    );
    terminal.input(b"x");
    assert_eq!(keys.try_recv().unwrap(), b"x");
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
fn nothing_is_ended_when_the_shell_changed_during_the_check() {
    let (terminal, keys, _) = terminal();
    let shared = Arc::clone(&terminal.shared);
    let held = Arc::new(AtomicBool::new(false));
    // A restart (a new generation) comes between the list and the end.
    let answer = terminal.begin_end_with(&Agreed::Anything, hold_with(&held), |_, _| {
        lock(&shared).generation += 1;
        Some(Vec::new())
    });
    assert!(answer.is_err());
    assert!(lock(&shared).session.is_some(), "the shell was not taken");
    assert!(!held.load(Ordering::SeqCst), "the shell goes on");

    // Keys typed during the check wait, and go on when nothing is ended.
    let answer = terminal.begin_end_with(&Agreed::Only(Vec::new()), hold_with(&held), |_, _| {
        terminal.input(b"typed");
        assert!(keys.try_recv().is_err(), "keys wait during the check");
        Some(vec![found(7, false)])
    });
    assert_eq!(answer.err().unwrap().programs, [found(7, false).program]);
    assert_eq!(keys.try_recv().unwrap(), b"typed");
    assert!(lock(&shared).session.is_some());
}

#[test]
fn the_shell_is_held_still_from_the_list_until_it_is_ended() {
    let (terminal, keys, _) = terminal();
    let held = Arc::new(AtomicBool::new(false));
    // Not agreed: the shell was held while its programs were listed, and goes on after.
    let answer = terminal.begin_end_with(&Agreed::Only(Vec::new()), hold_with(&held), |_, _| {
        assert!(held.load(Ordering::SeqCst), "listed while held still");
        Some(vec![found(7, false)])
    });
    assert!(answer.is_err());
    assert!(!held.load(Ordering::SeqCst));

    // Agreed: the shell is taken still held, keys typed meanwhile go with it, and it is held
    // until it is ended.
    let ending = terminal
        .begin_end_with(&Agreed::Only(Vec::new()), hold_with(&held), |_, _| {
            terminal.input(b"lost with the shell");
            Some(vec![found(8, true)])
        })
        .ok()
        .unwrap();
    assert!(lock(&terminal.shared).session.is_none());
    assert!(keys.try_recv().is_err());
    assert!(held.load(Ordering::SeqCst), "held until ended");
    ending.finish();
    assert!(!held.load(Ordering::SeqCst));
}

#[test]
fn a_shell_that_cannot_be_held_still_is_ended_only_when_anything_may_be() {
    let (terminal, _keys, _) = terminal();
    let answer = terminal.begin_end_with(&Agreed::Only(Vec::new()), cannot_hold, |_, _| {
        Some(Vec::new())
    });
    let programs = answer.err().unwrap();
    assert!(!programs.known, "what may start is not known");
    assert!(lock(&terminal.shared).session.is_some());

    let ending = terminal.begin_end_with(&Agreed::Anything, cannot_hold, |_, _| None);
    assert!(ending.is_ok());
}

#[test]
fn once_an_end_is_taken_no_shell_starts_and_every_request_waits_for_it() {
    let terminal = ended_terminal();
    let steps = lock(&terminal.shared).record.steps.clone();
    let first = terminal
        .begin_end_with(&Agreed::Only(Vec::new()), cannot_hold, |_, _| {
            Some(Vec::new())
        })
        .ok()
        .unwrap();
    assert!(terminal.restart().is_err(), "no shell starts once taken");
    assert_eq!(
        lock(&terminal.shared).record.steps,
        steps,
        "nothing new recorded"
    );

    // A request that comes later neither checks nor takes anything: it waits for the first.
    let second = terminal
        .begin_end_with(&Agreed::Only(Vec::new()), cannot_hold, |_, _| {
            panic!("a later request lists nothing")
        })
        .ok()
        .unwrap();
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
fn no_new_shell_starts_while_timo_checks_what_to_end() {
    let (terminal, _keys, _) = terminal();
    let mut inner = lock(&terminal.shared);
    inner.session = None;
    inner.ended = Some(Some(0));
    inner.checks = 1;
    assert!(inner.may_restart().is_err());
    inner.checks = 0;
    assert!(inner.may_restart().unwrap());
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

/// A real shell given two programs before the check: held still, it does not start the
/// second when the first ends; let go, it does.
#[cfg(unix)]
#[test]
fn a_shell_held_still_starts_nothing_until_it_goes_on() {
    use std::process::{Command, Stdio};

    let mut shell = Command::new("sh")
        .args(["-c", "sleep 1; sleep 30; true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let info = procs::lookup(shell.id()).unwrap();
    let children = || procs::children(&info).map(|c| c.len());
    assert!(
        eventually(|| children() == Some(1)),
        "the first program runs"
    );
    let process = Arc::new(Process {
        reaper: session::Reaper::new(i32::try_from(shell.id()).ok()),
    });
    let still = process.hold_still().unwrap();
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        children(),
        Some(0),
        "the first ended and nothing new started"
    );
    drop(still);
    assert!(eventually(|| children() == Some(1)), "the shell went on");
    for child in procs::children(&info).unwrap() {
        // SAFETY: a child of the test's own shell, which has not collected it.
        unsafe { libc::kill(child.pid as i32, libc::SIGKILL) };
    }
    let _ = shell.kill();
    shell.wait().unwrap();
}

/// A shell held still has not ended, and letting it go on does not wait for the thread that
/// waits for its end: that thread never waits while it holds what letting go needs.
#[cfg(unix)]
#[test]
fn a_shell_held_still_is_not_taken_for_ended_and_goes_on_at_once() {
    use std::process::{Command, Stdio};

    let child = Command::new("sleep")
        .arg("30")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let process = Arc::new(Process {
        reaper: session::Reaper::new(i32::try_from(child.id()).ok()),
    });
    let (ended_tx, ended) = mpsc::channel();
    let waiter = Arc::clone(&process);
    let mut shell: session::ShellChild = Box::new(child);
    thread::spawn(move || {
        let _ = ended_tx.send(session::wait_for_shell(&mut shell, &waiter));
    });

    for _ in 0..3 {
        let still = process.hold_still().unwrap();
        assert!(
            ended.recv_timeout(Duration::from_millis(300)).is_err(),
            "a shell held still has not ended"
        );
        let (went_on_tx, went_on) = mpsc::channel();
        thread::spawn(move || {
            drop(still);
            let _ = went_on_tx.send(());
        });
        assert!(
            went_on.recv_timeout(Duration::from_secs(2)).is_ok(),
            "letting it go on waits for nothing"
        );
        assert!(
            ended.recv_timeout(Duration::from_millis(200)).is_err(),
            "a shell that went on has not ended"
        );
    }
    let still = process.hold_still().unwrap();
    process.end();
    let end = ended
        .recv_timeout(Duration::from_secs(5))
        .expect("the end of a shell ended while held still is seen");
    assert!(end.is_ok(), "{end:?}");
    drop(still);
}

/// Unix: a shell that ended is not held still, so what it left is not taken as held either.
#[cfg(unix)]
#[test]
fn a_shell_that_ended_is_not_taken_as_held_still() {
    use std::process::{Command, Stdio};

    let mut shell = Command::new("sh")
        .args(["-c", "exit 3"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = i32::try_from(shell.id()).unwrap();
    let process = Arc::new(Process {
        reaper: session::Reaper::new(Some(pid)),
    });
    process.reaper.wait_for_end(pid).unwrap();
    assert!(process.hold_still().is_err());
    assert_eq!(shell.wait().unwrap().code(), Some(3));
}

/// Unix: ending the terminal hangs the shell up and lets it go on, also when it was held
/// still: it runs what it does on a hang-up (saving its history, for one) and ends by
/// itself, not by SIGKILL.
#[cfg(unix)]
#[test]
fn ending_hangs_the_shell_up_and_it_ends_by_itself() {
    use std::process::{Command, Stdio};

    let saved = std::env::temp_dir().join(format!("timo-hangup-{}", std::process::id()));
    let ready = std::env::temp_dir().join(format!("timo-hangup-ready-{}", std::process::id()));
    let _ = std::fs::remove_file(&saved);
    let _ = std::fs::remove_file(&ready);
    // The shell says when its trap is set: a hang-up before that ends it the default way.
    // Left alone it ends by itself after about 30 s, with another code, so a test that fails
    // before the end leaves nothing running.
    let mut shell = Command::new("sh")
        .args([
            "-c",
            "trap 'echo saved > \"$F\"; exit 0' HUP; : > \"$R\"; i=0; \
             while [ $i -lt 600 ]; do sleep 0.05; i=$((i + 1)); done; exit 7",
        ])
        .env("F", &saved)
        .env("R", &ready)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let set = std::time::Instant::now();
    while !ready.exists() {
        assert!(
            set.elapsed() < Duration::from_secs(10),
            "the trap was not set"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let pid = i32::try_from(shell.id()).unwrap();
    let process = Arc::new(Process {
        reaper: session::Reaper::new(Some(pid)),
    });
    let (input, _keys) = mpsc::channel();
    let mut inner = Inner::new(24, 80);
    inner.session = Some(Session {
        pty: Box::new(FakePty(PtySeen::default())),
        input,
        process,
        shell: procs::lookup(shell.id()),
    });
    let terminal = Terminal {
        shared: Arc::new(Mutex::new(inner)),
        command: Arc::new(|| CommandBuilder::new("timo-test-no-such-shell")),
    };
    // Nothing but the shell runs, so it is ended without asking, held still until then.
    let Ok(ending) =
        terminal.begin_end_with(&Agreed::Only(Vec::new()), Process::hold_still, |_, _| {
            Some(Vec::new())
        })
    else {
        panic!("the end was not taken");
    };
    ending.finish();
    let status = shell.wait().unwrap();
    assert_eq!(status.code(), Some(0), "it ended by itself: {status:?}");
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), "saved\n");
    let _ = std::fs::remove_file(&saved);
    let _ = std::fs::remove_file(&ready);
}
