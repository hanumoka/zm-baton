//! What a window that has just attached gets: the core's record of the output.
//!
//! The core does not redraw its own idea of the screen. The window's terminal (xterm.js) and
//! the core's screen parser (vt100) do not read every sequence the same way (1047, scroll
//! regions, and more), so a screen redrawn by vt100 can differ from what a window that stayed
//! attached shows. Instead the core keeps the output itself, with the size changes between
//! it, and a window that attaches reads it again in its own terminal:
//! 1. reset the terminal and size it as the record began;
//! 2. read the output, changing the size where the record says;
//! 3. then the live output.
//!
//! A window that stayed attached read the same bytes at the same sizes, so both end up the
//! same.
//!
//! A window that stays attached changes its size only when the core tells it (`Resized`), at
//! the same place in the output as the record has it. zm-docs DEC-0291 chose this way of
//! restoring the screen.
//!
//! The record is cut when it passes 16 MiB of output, so it does not grow for ever. Then the
//! screen parser's state, redrawn (`Screens::restore_bytes`), starts the new record; what
//! vt100 reads differently from xterm.js is lost at that place (a known limit DEC-0291
//! accepted, hardening backlog H-129).
//!
//! The screen parser also answers the terminal queries (`replies`). It reads the output only
//! up to the last place where nothing is unfinished (`stream::Held`), so a cut is never made
//! inside a sequence.

use std::num::NonZeroU16;

use crate::stream;

/// The record is cut when it holds more output than this.
pub const MAX_RECORD: usize = 16 * 1024 * 1024;
/// Output is kept in pieces up to this size.
const PIECE: usize = 64 * 1024;

/// The screen parser and a copy of the normal screen taken when the alternate one came up.
/// vt100 does not show the normal screen while the alternate one is in use.
pub struct Screens<CB: vt100::Callbacks> {
    pub parser: vt100::Parser<CB>,
    normal: Option<vt100::Screen>,
}

impl<CB: vt100::Callbacks> Screens<CB> {
    pub fn new(parser: vt100::Parser<CB>) -> Self {
        Self {
            parser,
            normal: None,
        }
    }

    /// Reads output that starts and ends with nothing unfinished (`stream::Held`).
    pub fn process(&mut self, bytes: &[u8]) {
        let mut from = 0;
        for at in stream::alternate_switches(bytes) {
            // Up to the final byte of the switch: the parser holds the sequence but has not
            // switched yet.
            self.parser.process(&bytes[from..at]);
            if !self.parser.screen().alternate_screen() {
                self.normal = Some(self.parser.screen().clone());
            }
            from = at;
        }
        self.parser.process(&bytes[from..]);
        if !self.parser.screen().alternate_screen() {
            self.normal = None;
        }
    }

    pub fn set_size(&mut self, rows: NonZeroU16, cols: NonZeroU16) {
        self.parser.set_size(rows, cols);
        if let Some(normal) = &mut self.normal {
            normal.set_size(rows, cols);
        }
    }

    /// The size a terminal asked for `rows` and `cols` can take without losing text: each as
    /// asked for, or as it is now where fewer would cut text. Given fewer rows or columns,
    /// Windows' console and xterm.js do not keep the same text, and the console then writes its
    /// own screen over the window's, so that text cannot be read in any window again (measured
    /// on Windows 26300):
    /// - fewer rows cut, on the normal screen, also while the alternate one is up, a line with
    ///   text below the cursor at row `rows` or further down (round 25 of the PR #64 review,
    ///   finding 267); on the alternate screen, which keeps no lines above it, a line with text
    ///   at row `rows` or further down, and the top lines if the cursor is there (round 26,
    ///   finding 279);
    /// - fewer columns cut, on either screen, text at column `cols` or further right, a line
    ///   that goes on in the next one, and the cursor at column `cols` or further right, also
    ///   on a line with no text: the console wraps such lines again, and takes the lines that no
    ///   longer fit from the top, where xterm.js keeps them (round 26, finding 277; round 27,
    ///   finding 288).
    ///
    /// Text is all but a space (U+0020) or a cell with nothing written: the console wraps a line
    /// again for any other character, also for a no-break space (U+00A0) or an ideographic one
    /// (U+3000); a space with a background color does not make it wrap (round 27, finding
    /// 289).
    ///
    /// A program that draws its screen again at a new size would do without what is kept back
    /// here, but a program that ended does not draw again.
    pub fn fitting(&self, rows: u16, cols: u16) -> (u16, u16) {
        let screen = self.parser.screen();
        let (now_rows, now_cols) = (screen.size().0.get(), screen.size().1.get());
        let (normal, alternate) = if screen.alternate_screen() {
            (self.normal.as_ref(), Some(screen))
        } else {
            (Some(screen), None)
        };
        let rows = if rows < now_rows
            && (normal.is_some_and(|normal| cuts_below_cursor(normal, rows))
                || alternate.is_some_and(|alternate| cuts_rows(alternate, rows)))
        {
            now_rows
        } else {
            rows
        };
        let cols = if cols < now_cols
            && normal
                .into_iter()
                .chain(alternate)
                .any(|screen| cuts_columns(screen, cols))
        {
            now_cols
        } else {
            cols
        };
        (rows, cols)
    }

    /// Bytes that draw the parser's screens on a reset terminal of the same size: the
    /// scrollback, the normal screen, the alternate screen if one is up (so the normal one
    /// comes back when the program ends), and the input modes. Leaves the parser as it was.
    pub fn restore_bytes(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        let screen = self.parser.screen_mut();
        if screen.alternate_screen() {
            match &self.normal {
                Some(normal) => draw(&mut out, &mut normal.clone()),
                None => out.extend_from_slice(b"\x1bc"),
            }
            out.extend_from_slice(b"\x1b[?1049h");
            out.extend_from_slice(screen.contents_formatted().as_bytes());
        } else {
            draw(&mut out, screen);
        }
        out.extend_from_slice(screen.input_mode_formatted().as_bytes());
        out
    }
}

/// Whether `row` of `screen` has text at column `from` or further right (`fitting`); the
/// second half of a wide character counts, as its first half does not fit before `from`.
fn has_text(screen: &vt100::Screen, row: u16, from: u16) -> bool {
    (from..screen.size().1.get()).any(|col| {
        screen.cell(row, col).is_some_and(|cell| {
            let text = cell.contents();
            cell.is_wide_continuation() || !(text.is_empty() || text == " ")
        })
    })
}

/// A line with text below the cursor, at row `rows` or further down.
fn cuts_below_cursor(screen: &vt100::Screen, rows: u16) -> bool {
    let (cursor, _) = screen.cursor_position();
    (rows.max(cursor.saturating_add(1))..screen.size().0.get()).any(|row| has_text(screen, row, 0))
}

/// A line with text at row `rows` or further down, or the cursor there.
fn cuts_rows(screen: &vt100::Screen, rows: u16) -> bool {
    screen.cursor_position().0 >= rows
        || (rows..screen.size().0.get()).any(|row| has_text(screen, row, 0))
}

/// Text at column `cols` or further right, a line that goes on in the next one, or the cursor
/// at column `cols` or further right.
fn cuts_columns(screen: &vt100::Screen, cols: u16) -> bool {
    screen.cursor_position().1 >= cols
        || (0..screen.size().0.get())
            .any(|row| screen.row_wrapped(row) || has_text(screen, row, cols))
}

/// A reset, the scrollback and the screen with its cursor.
fn draw(out: &mut Vec<u8>, screen: &mut vt100::Screen) {
    out.extend_from_slice(b"\x1bc");
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    let lines = scrollback_lines(screen, rows, cols);
    for line in &lines {
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\x1b[m\r\n");
    }
    if !lines.is_empty() {
        // Push every printed line into the client's scrollback and leave a blank screen.
        for _ in 1..rows {
            out.extend_from_slice(b"\r\n");
        }
    }
    out.extend_from_slice(screen.contents_formatted().as_bytes());
}

/// The scrollback, oldest line first, each with its colors.
fn scrollback_lines(screen: &mut vt100::Screen, rows: u16, cols: u16) -> Vec<String> {
    let total = screen.scrollback_len();
    let page = usize::from(rows);
    let mut lines = Vec::with_capacity(total);
    // With the view scrolled back by `offset`, its top rows are scrollback lines
    // total-offset, total-offset+1, ... so paging down from the oldest line reads them all.
    let mut offset = total;
    while offset > 0 {
        screen.set_scrollback(offset);
        let take = offset.min(page);
        lines.extend(screen.rows_formatted(0, cols).take(take));
        offset -= take;
    }
    screen.set_scrollback(0);
    lines
}

/// One step of the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Output(Vec<u8>),
    Resize {
        rows: u16,
        cols: u16,
    },
    /// The shell ended here (`ShellExited`), with its exit code if the OS gave one. A window
    /// says so under its terminal once it read the record to this place, as a window that
    /// stayed attached did.
    Exited(Option<u32>),
}

/// The output since the record began, with the size changes between it, in order.
#[derive(Debug, Clone)]
pub struct Record {
    /// The size when the record began.
    pub rows: u16,
    pub cols: u16,
    /// Bytes that draw what was on the terminal when the record began; empty for a terminal
    /// that had just started.
    pub base: Vec<u8>,
    pub steps: Vec<Step>,
    output: usize,
    max: usize,
}

impl Record {
    pub fn new(rows: u16, cols: u16) -> Self {
        Self::with_limit(rows, cols, MAX_RECORD)
    }

    pub(crate) fn with_limit(rows: u16, cols: u16, max: usize) -> Self {
        Self {
            rows,
            cols,
            base: Vec::new(),
            steps: Vec::new(),
            output: 0,
            max,
        }
    }

    pub fn push_output(&mut self, bytes: &[u8]) {
        self.output += bytes.len();
        if let Some(Step::Output(last)) = self.steps.last_mut()
            && last.len() + bytes.len() <= PIECE
        {
            last.extend_from_slice(bytes);
            return;
        }
        self.steps.push(Step::Output(bytes.to_vec()));
    }

    pub fn push_resize(&mut self, rows: u16, cols: u16) {
        self.steps.push(Step::Resize { rows, cols });
    }

    pub fn push_exit(&mut self, code: Option<u32>) {
        self.steps.push(Step::Exited(code));
    }

    /// Whether the record holds more output than its limit.
    pub fn is_full(&self) -> bool {
        self.output > self.max
    }

    /// Starts the record again from a drawn state: `base` draws the screen parser's state at
    /// `rows`×`cols`, and `unread` is the output sent since, which that state has not read.
    pub fn restart_from(&mut self, rows: u16, cols: u16, base: Vec<u8>, unread: &[u8]) {
        *self = Self {
            base,
            ..Self::with_limit(rows, cols, self.max)
        };
        if !unread.is_empty() {
            self.push_output(unread);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::Held;

    fn parser(rows: u16, cols: u16) -> vt100::Parser {
        vt100::Parser::new(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
            100,
        )
    }

    fn screens(rows: u16, cols: u16) -> Screens<()> {
        Screens::new(parser(rows, cols))
    }

    fn size(parser: &mut vt100::Parser, rows: u16, cols: u16) {
        parser.set_size(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
        );
    }

    fn scrollback_text(parser: &mut vt100::Parser) -> Vec<String> {
        let screen = parser.screen_mut();
        let (rows, cols) = screen.size();
        let total = screen.scrollback_len();
        let mut lines = Vec::new();
        let mut offset = total;
        while offset > 0 {
            screen.set_scrollback(offset);
            let take = offset.min(usize::from(rows.get()));
            lines.extend(screen.rows(0, cols.get()).take(take));
            offset -= take;
        }
        screen.set_scrollback(0);
        lines
    }

    fn redrawn(core: &mut Screens<()>) -> vt100::Parser {
        let (rows, cols) = core.parser.screen().size();
        let mut client = parser(rows.get(), cols.get());
        client.process(&core.restore_bytes());
        client
    }

    fn same(a: &vt100::Parser, b: &vt100::Parser, context: &str) {
        let (a, b) = (a.screen(), b.screen());
        assert_eq!(a.contents_formatted(), b.contents_formatted(), "{context}");
        assert_eq!(a.cursor_position(), b.cursor_position(), "{context}");
        assert_eq!(a.alternate_screen(), b.alternate_screen(), "{context}");
        assert_eq!(
            a.input_mode_formatted(),
            b.input_mode_formatted(),
            "{context}"
        );
    }

    /// Reads a record the way the window does (src/replay.ts), into a terminal.
    fn replay(record: &Record) -> vt100::Parser {
        let mut client = parser(record.rows, record.cols);
        client.process(&record.base);
        for step in &record.steps {
            match step {
                Step::Output(bytes) => client.process(bytes),
                Step::Resize { rows, cols } => size(&mut client, *rows, *cols),
                Step::Exited(_) => {}
            }
        }
        client
    }

    /// What the core does with each read and resize: record it, and let the screen parser
    /// read what is finished. `live` is a window that stayed attached all along.
    struct Core {
        record: Record,
        screens: Screens<()>,
        held: Held,
        live: vt100::Parser,
    }

    impl Core {
        fn new(rows: u16, cols: u16, limit: usize) -> Self {
            Self {
                record: Record::with_limit(rows, cols, limit),
                screens: screens(rows, cols),
                held: Held::default(),
                live: parser(rows, cols),
            }
        }

        fn output(&mut self, bytes: &[u8]) {
            self.record.push_output(bytes);
            self.live.process(bytes);
            let (ready, _) = self.held.pass(bytes);
            self.screens.process(&ready);
            if self.record.is_full() {
                let (rows, cols) = self.screens.parser.screen().size();
                let base = self.screens.restore_bytes();
                self.record
                    .restart_from(rows.get(), cols.get(), base, self.held.tail());
            }
        }

        fn resize(&mut self, rows: u16, cols: u16) {
            self.record.push_resize(rows, cols);
            size(&mut self.live, rows, cols);
            self.screens.set_size(
                NonZeroU16::new(rows).unwrap(),
                NonZeroU16::new(cols).unwrap(),
            );
        }
    }

    const SESSION: [&[u8]; 8] = [
        "한글 prompt> ".as_bytes(),
        b"\x1b[31mred\x1b[m\r\nline\r\nline\r\n",
        b"\x1b]0;\xed\x95\x9c title\x07",
        b"\x1b[?1049h\x1b[2;3rA\r\nB\r\nC\r\nD",
        b"\x1b[?2004h\x1b[?1h",
        b"\x1b[r\x1b[?1049l",
        b"after \x1b[1;2H\x1b[K",
        b"end\r\n",
    ];

    #[test]
    fn a_window_reading_the_record_at_any_moment_matches_one_that_stayed() {
        let whole: Vec<u8> = SESSION.concat();
        for split in 0..=whole.len() {
            let mut core = Core::new(5, 20, MAX_RECORD);
            core.output(&whole[..split]);
            core.resize(6, 24);
            let mut client = replay(&core.record);
            same(&client, &core.live, &format!("at {split}"));
            core.output(&whole[split..]);
            client.process(&whole[split..]);
            same(
                &client,
                &core.live,
                &format!("after the rest, split at {split}"),
            );
            assert_eq!(
                scrollback_text(&mut client),
                scrollback_text(&mut core.live)
            );
        }
    }

    #[test]
    fn sizes_are_replayed_between_the_output_they_came_between() {
        let mut core = Core::new(4, 10, MAX_RECORD);
        core.output(b"0123456789abc\r\n");
        core.resize(4, 5);
        core.output(b"xyz\r\n0123456");
        core.resize(3, 12);
        core.output(b"\r\nlast");
        assert_eq!(
            core.record
                .steps
                .iter()
                .filter(|s| matches!(s, Step::Resize { .. }))
                .count(),
            2
        );
        let client = replay(&core.record);
        same(&client, &core.live, "after two resizes");
    }

    #[test]
    fn a_full_record_starts_again_from_the_drawn_screen_and_the_unread_tail() {
        let mut core = Core::new(5, 20, 64);
        for i in 0..20 {
            core.output(format!("line {i}\r\n").as_bytes());
        }
        assert!(!core.record.base.is_empty(), "the record was cut");
        // A read that fills the record again and ends inside a title: the new record holds
        // only that unfinished title.
        let mut read = vec![b'x'; 64];
        read.extend_from_slice(b"\x1b]0;unfinished");
        core.output(&read);
        assert_eq!(
            core.record.steps,
            vec![Step::Output(b"\x1b]0;unfinished".to_vec())]
        );
        core.output(b"\x07done");
        let client = replay(&core.record);
        same(&client, &core.live, "after the cut");
    }

    #[test]
    fn output_is_kept_in_pieces() {
        let mut record = Record::new(5, 20);
        record.push_output(&vec![b'a'; PIECE - 1]);
        record.push_output(b"b");
        record.push_output(b"c");
        assert_eq!(record.steps.len(), 2);
        assert!(!record.is_full());
    }

    #[test]
    fn the_screen_scrollback_and_cursor_are_redrawn() {
        let mut core = screens(5, 30);
        for i in 0..12 {
            core.process(format!("line {i}\r\n").as_bytes());
        }
        core.process("\x1b[31m한글 red\x1b[m prompt> ".as_bytes());
        let mut client = redrawn(&mut core);
        same(&client, &core.parser, "after redraw");
        assert_eq!(
            scrollback_text(&mut client),
            scrollback_text(&mut core.parser)
        );
        assert_eq!(scrollback_text(&mut core.parser).len(), 8);
    }

    #[test]
    fn the_normal_screen_comes_back_after_a_redraw_on_the_alternate_one() {
        for (enter, leave) in [
            (&b"\x1b[?1049h"[..], &b"\x1b[?1049l"[..]),
            (b"\x1b[?47h", b"\x1b[?47l"),
            (b"\x1b[?01049h", b"\x1b[?1049l"),
            (b"\x1b[?25;1049h", b"\x1b[?1049l"),
        ] {
            let mut core = screens(6, 30);
            for i in 0..9 {
                core.process(format!("old {i}\r\n").as_bytes());
            }
            core.process(b"NORMAL $ ");
            core.process(enter);
            core.process(b"\x1b[H\x1b[2Jfull screen");
            let mut client = redrawn(&mut core);
            same(&client, &core.parser, "on the alternate screen");

            core.process(leave);
            client.process(leave);
            same(&client, &core.parser, "back on the normal screen");
            assert!(client.screen().contents().contains("NORMAL $"), "{enter:?}");
            assert_eq!(
                scrollback_text(&mut client),
                scrollback_text(&mut core.parser)
            );
        }
    }

    #[test]
    fn the_parser_view_is_left_on_the_live_screen() {
        let mut core = screens(3, 20);
        for i in 0..10 {
            core.process(format!("{i}\r\n").as_bytes());
        }
        let _ = core.restore_bytes();
        assert_eq!(core.parser.screen().scrollback(), 0);
    }
}
