//! Tests of a size kept back where it would cut text (rounds 26 and 27 of the PR #64 review):
//! fewer columns than a line or the cursor needs, fewer rows than the alternate screen needs, and
//! a size judged on output still in the console's pipe, or not read to its end.

use std::fs::File;
use std::io::Write;
use std::sync::atomic::AtomicUsize;

use super::*;

/// The sizes the clients were told, in order.
fn resized(live: &mut UnboundedReceiver<Event>) -> Vec<(u16, u16)> {
    events(live)
        .into_iter()
        .filter_map(|event| match event {
            Event::Resized { rows, cols } => Some((rows, cols)),
            _ => None,
        })
        .collect()
}

/// Fewer columns than a line on the screen needs are not handed over: the console wraps that
/// line again and takes the first line away, and xterm.js does not (finding 277). Nor are they
/// while a line goes on in the next one, or a wide character would not fit. The rows are, and
/// the columns kept back go at the next keys once nothing needs them.
#[test]
fn columns_that_would_wrap_a_line_again_are_kept_back() {
    let (terminal, keys, seen) = terminal();
    let mut live = terminal.attach().unwrap().events;
    let draw = |bytes: &[u8]| lock(&terminal.shared).screens.process(bytes);
    // 24×80: the first line on row 1, a line to column 64 on row 24, the cursor on row 5.
    draw(b"\x1b[1;1Htimo-first\x1b[24;1H");
    draw(&[b'L'; 56]);
    draw(b"timo-end\x1b[5;1H");
    terminal.resize(24, 54).unwrap();
    assert!(lock(&seen.sizes).is_empty());
    // Columns enough for that line: they go.
    terminal.resize(24, 64).unwrap();
    // A line that goes on in the next one, with nothing but spaces past column 60.
    draw(b"\x1b[2J\x1b[1;1H");
    draw(&[b' '; 64]);
    draw(b"x\x1b[5;1H");
    terminal.resize(24, 60).unwrap();
    // A wide character in columns 53 and 54.
    draw(b"\x1b[2J\x1b[1;53H\xea\xb0\x80\x1b[5;1H");
    terminal.resize(24, 53).unwrap();
    assert_eq!(*lock(&seen.sizes), [(24, 64)]);
    // Rows go even while the columns cannot.
    terminal.resize(20, 53).unwrap();
    assert_eq!(*lock(&seen.sizes), [(24, 64), (20, 64)]);
    // The character gone, keys hand the columns over before they go on.
    draw(b"\x1b[2J\x1b[5;1H");
    terminal.input(b"k");
    assert_eq!(keys.try_iter().collect::<Vec<_>>(), [b"k".to_vec()]);
    assert_eq!(*lock(&seen.sizes), [(24, 64), (20, 64), (20, 53)]);
    assert_eq!(resized(&mut live), [(24, 64), (20, 64), (20, 53)]);
}

/// On the alternate screen, which keeps no lines above it, fewer rows than a line with text
/// needs are not handed over, wherever the cursor is; nor are they if the cursor would push
/// the top lines out. Fewer columns than its text needs are not either (finding 279).
#[test]
fn the_alternate_screen_keeps_the_rows_and_columns_its_text_needs() {
    let (terminal, _keys, seen) = terminal();
    let draw = |bytes: &[u8]| lock(&terminal.shared).screens.process(bytes);
    // 24×80, an empty normal screen; on the alternate one text on row 24, the cursor on row 3.
    draw(b"\x1b[?1049h\x1b[24;1Htimo-alt\x1b[3;1H");
    terminal.resize(14, 80).unwrap();
    // The cursor on row 20, text only on row 1.
    draw(b"\x1b[2J\x1b[1;1Htimo-top\x1b[20;1H");
    terminal.resize(14, 80).unwrap();
    // Text in column 70.
    draw(b"\x1b[2J\x1b[1;70Hx\x1b[3;1H");
    terminal.resize(24, 60).unwrap();
    assert!(lock(&seen.sizes).is_empty());
    // Text on row 1 and the cursor on row 3 fit 14 rows and 60 columns.
    draw(b"\x1b[2J\x1b[1;1Htimo-top\x1b[3;1H");
    terminal.resize(14, 60).unwrap();
    assert_eq!(*lock(&seen.sizes), [(14, 60)]);
}

/// A size is judged on what the console wrote and is still in its pipe: that is taken onto the
/// screen first, and it keeps back the rows it would cut (finding 278). The output thread had
/// not taken it: it is in the pipe, as it would be while that thread waits for the lock.
#[test]
fn a_size_is_judged_on_what_is_still_in_the_consoles_pipe() {
    let (terminal, _keys, seen) = terminal();
    let mut live = terminal.attach().unwrap().events;
    let (output, console) = crate::pipe::output().unwrap();
    let mut console = File::from(console);
    lock(&terminal.shared).session.as_mut().unwrap().output = Some(Arc::new(output));
    lock(&terminal.shared).screens.process(b"\x1b[5;1H");
    console.write_all(b"\x1b[20;1Htimo-late\x1b[5;1H").unwrap();
    terminal.resize(14, 60).unwrap();
    assert_eq!(*lock(&seen.sizes), [(24, 60)]);
    // It reached the clients and the record before the size.
    let told = events(&mut live);
    let late = told
        .iter()
        .position(|event| matches!(event, Event::Output(bytes) if bytes.windows(9).any(|w| w == b"timo-late")))
        .expect("the output in the pipe was passed on");
    let size = told
        .iter()
        .position(|event| matches!(event, Event::Resized { .. }))
        .unwrap();
    assert!(late < size, "{told:?}");
    assert!(recorded(&lock(&terminal.shared).record).ends_with(b"timo-late\x1b[5;1H"));
    // With nothing below the cursor in the pipe, the rows go.
    console.write_all(b"\x1b[20;1H\x1b[2K\x1b[5;1H").unwrap();
    terminal.resize(14, 60).unwrap();
    assert_eq!(*lock(&seen.sizes), [(24, 60), (14, 60)]);
}

/// The cursor counts as text for the columns, also on a line with nothing else: the console wraps
/// its line again (round 27, finding 288). So do characters other than a space, such as a
/// no-break or an ideographic space (finding 289); spaces with a background color do not.
#[test]
fn the_cursor_and_spaces_other_than_a_space_keep_the_columns() {
    let (terminal, keys, seen) = terminal();
    let draw = |bytes: &[u8]| lock(&terminal.shared).screens.process(bytes);
    // 24×80: text on rows 1 and 24, the cursor on row 24 in column 78, nothing else there.
    draw(b"\x1b[1;1Htimo-first\x1b[24;1Htimo-last\x1b[24;78H");
    terminal.resize(24, 54).unwrap();
    // The cursor in column 54 does not fit 53 columns; it fits 54.
    draw(b"\x1b[24;54H");
    terminal.resize(24, 53).unwrap();
    assert!(lock(&seen.sizes).is_empty());
    terminal.resize(24, 54).unwrap();
    assert_eq!(*lock(&seen.sizes), [(24, 54)]);
    // 24×54 now. A no-break space, then an ideographic one, in column 41; the cursor on row 5.
    draw("\x1b[24;41H\u{a0}\x1b[5;1H".as_bytes());
    terminal.resize(24, 40).unwrap();
    draw("\x1b[24;41H\u{3000}\x1b[5;1H".as_bytes());
    terminal.resize(24, 40).unwrap();
    assert_eq!(*lock(&seen.sizes), [(24, 54)]);
    // Spaces with a background color over row 24: the columns go at the next keys.
    draw(b"\x1b[24;1H\x1b[44m\x1b[2K");
    draw(&[b' '; 53]);
    draw(b"\x1b[m\x1b[5;1H");
    terminal.input(b"k");
    assert_eq!(keys.try_iter().count(), 1);
    assert_eq!(*lock(&seen.sizes), [(24, 54), (24, 40)]);
}

/// The pipe stood in for while a size takes what is left in it: one that fails, and one that
/// never runs dry, each read moving the cursor to row 5.
struct Pipe {
    fails: bool,
    reads: AtomicUsize,
}

impl Left for Pipe {
    fn take_left(&self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.fails {
            return Err(io::Error::other("timo-test: the pipe failed"));
        }
        let step = b"\x1b[5;1H";
        buf[..step.len()].copy_from_slice(step);
        Ok(Some(step.len()))
    }
}

/// Fewer rows or columns are not handed over unless the console's pipe was read to its end: a
/// read that failed, or output still there after the reads a size takes, keeps them back (round
/// 27, finding 291). More rows and columns go.
#[test]
fn a_pipe_not_read_to_its_end_keeps_fewer_rows_and_columns_back() {
    for fails in [true, false] {
        let (terminal, _keys, seen) = terminal();
        let pipe = Arc::new(Pipe {
            fails,
            reads: AtomicUsize::new(0),
        });
        lock(&terminal.shared).session.as_mut().unwrap().output = Some(pipe.clone());
        terminal.resize(14, 60).unwrap();
        assert!(lock(&seen.sizes).is_empty(), "fails: {fails}");
        assert!(pipe.reads.load(Ordering::SeqCst) >= 2, "fails: {fails}");
        terminal.resize(30, 100).unwrap();
        assert_eq!(*lock(&seen.sizes), [(30, 100)], "fails: {fails}");
    }
}
