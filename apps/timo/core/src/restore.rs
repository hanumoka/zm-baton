//! The core's screen state, and the bytes that redraw it in a client that has just attached.
//!
//! The core keeps the terminal's screen state itself (zm-docs DEC-0289 2-4) instead of
//! replaying the output it received. On attach it sends, in order:
//! 1. a full reset, so the client starts clean;
//! 2. the scrollback lines, oldest first, scrolled up into the client's scrollback;
//! 3. the normal screen with colors and the cursor position;
//! 4. if a full-screen program (vim, less, claude) shows the alternate screen: the switch to
//!    it and its contents, so the normal screen comes back when the program ends;
//! 5. the input modes (bracketed paste, application cursor keys, mouse reporting).
//!
//! The screen parser (vt100) does not show the normal screen while the alternate one is in
//! use, so `Screens` copies the normal screen just before each switch to the alternate one.

use std::num::NonZeroU16;

use crate::stream;

/// The screen parser and a copy of the normal screen taken when the alternate one came up.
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

    /// Reads output that holds only finished sequences (`stream::Held`).
    pub fn process(&mut self, bytes: &[u8]) {
        let mut from = 0;
        for at in stream::alternate_entries(bytes) {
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

    /// Builds the redraw for the current screens. Leaves the parser as it was.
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

    fn restored(core: &mut Screens<()>) -> vt100::Parser {
        let (rows, cols) = core.parser.screen().size();
        let mut client = parser(rows.get(), cols.get());
        client.process(&core.restore_bytes());
        client
    }

    fn same_screen(client: &vt100::Parser, core: &Screens<()>, context: &str) {
        let (client, core) = (client.screen(), core.parser.screen());
        assert_eq!(client.contents(), core.contents(), "{context}");
        assert_eq!(
            client.contents_formatted(),
            core.contents_formatted(),
            "{context}"
        );
        assert_eq!(
            client.alternate_screen(),
            core.alternate_screen(),
            "{context}"
        );
    }

    #[test]
    fn the_screen_scrollback_and_cursor_come_back() {
        let mut core = screens(5, 30);
        for i in 0..12 {
            core.process(format!("line {i}\r\n").as_bytes());
        }
        core.process("\x1b[31m한글 red\x1b[m prompt> ".as_bytes());
        let mut client = restored(&mut core);

        same_screen(&client, &core, "after restore");
        assert_eq!(
            client.screen().cursor_position(),
            core.parser.screen().cursor_position()
        );
        assert_eq!(
            scrollback_text(&mut client),
            scrollback_text(&mut core.parser)
        );
        assert_eq!(scrollback_text(&mut core.parser).len(), 8);
        let (row, _) = core.parser.screen().cursor_position();
        assert_eq!(
            client.screen().cell(row, 0).unwrap().fgcolor(),
            vt100::Color::Idx(1),
            "colors survive"
        );
    }

    #[test]
    fn a_short_screen_has_no_scrollback_to_send() {
        let mut core = screens(10, 40);
        core.process(b"PS C:\\> ");
        let mut client = restored(&mut core);
        same_screen(&client, &core, "after restore");
        assert!(scrollback_text(&mut client).is_empty());
    }

    #[test]
    fn the_alternate_screen_and_input_modes_come_back() {
        let mut core = screens(6, 30);
        core.process(b"before\r\n\x1b[?1049h\x1b[Hfull screen app\x1b[?2004h\x1b[?1h");
        let client = restored(&mut core);
        assert!(client.screen().alternate_screen());
        same_screen(&client, &core, "after restore");
        assert!(client.screen().bracketed_paste());
        assert!(client.screen().application_cursor());
    }

    #[test]
    fn the_normal_screen_comes_back_when_the_full_screen_program_ends() {
        for (enter, leave) in [
            (&b"\x1b[?1049h"[..], &b"\x1b[?1049l"[..]),
            (b"\x1b[?47h", b"\x1b[?47l"),
        ] {
            let mut core = screens(6, 30);
            for i in 0..9 {
                core.process(format!("old {i}\r\n").as_bytes());
            }
            core.process(b"NORMAL $ ");
            core.process(enter);
            core.process(b"\x1b[H\x1b[2Jfull screen");
            let mut client = restored(&mut core);
            same_screen(&client, &core, "on the alternate screen");

            core.process(leave);
            client.process(leave);
            same_screen(&client, &core, "back on the normal screen");
            assert!(client.screen().contents().contains("NORMAL $"));
            assert_eq!(
                scrollback_text(&mut client),
                scrollback_text(&mut core.parser)
            );
        }
    }

    #[test]
    fn a_window_attaching_between_any_two_reads_sees_the_same_screen() {
        let samples: [&[u8]; 4] = [
            "한글 prompt> 끝".as_bytes(),
            b"a\x1b[31mX\x1b[m b",
            b"t\x1b]0;title\x07after",
            b"x\x1b[?1049h\x1b[Hfull\x1b[?1049ly",
        ];
        for bytes in samples {
            for split in 0..=bytes.len() {
                let mut held = Held::default();
                let mut core = screens(5, 20);
                core.process(&held.pass(&bytes[..split]));
                let mut client = restored(&mut core);
                let rest = held.pass(&bytes[split..]);
                core.process(&rest);
                client.process(&rest);
                same_screen(&client, &core, &format!("{bytes:?} split at {split}"));
            }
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
