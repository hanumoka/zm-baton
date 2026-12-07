//! Tests of a size kept back where it would cut text (round 26 of the PR #64 review): fewer
//! columns than a line needs, fewer rows than the alternate screen needs, and a size judged on
//! output still in the console's pipe.

use std::fs::File;
use std::io::Write;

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
