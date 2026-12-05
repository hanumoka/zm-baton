//! The bytes that redraw the core's terminal in a client that has just attached.
//!
//! The core keeps the terminal's screen state itself (zm-docs DEC-0289 2-4) instead of
//! replaying the output it received. On attach it sends, in order:
//! 1. a full reset, so the client starts clean;
//! 2. the scrollback lines, oldest first, scrolled up into the client's scrollback;
//! 3. the visible screen with colors and the cursor position;
//! 4. the input modes (bracketed paste, application cursor keys, mouse reporting).
//!
//! On the alternate screen (vim, less) only that screen is sent: vt100 does not expose the
//! normal screen underneath while the alternate one is shown.

/// Builds the redraw for the parser's current screen. Leaves the parser as it was.
pub fn restore_bytes<CB: vt100::Callbacks>(parser: &mut vt100::Parser<CB>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x1bc");
    let screen = parser.screen_mut();
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    if screen.alternate_screen() {
        out.extend_from_slice(b"\x1b[?1049h");
    } else {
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
    }
    out.extend_from_slice(screen.contents_formatted().as_bytes());
    out.extend_from_slice(screen.input_mode_formatted().as_bytes());
    out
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
    use std::num::NonZeroU16;

    use super::*;

    fn parser(rows: u16, cols: u16) -> vt100::Parser {
        vt100::Parser::new(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
            100,
        )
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

    fn restored(core: &mut vt100::Parser) -> vt100::Parser {
        let (rows, cols) = core.screen().size();
        let mut client = parser(rows.get(), cols.get());
        client.process(&restore_bytes(core));
        client
    }

    #[test]
    fn the_screen_scrollback_and_cursor_come_back() {
        let mut core = parser(5, 30);
        for i in 0..12 {
            core.process(format!("line {i}\r\n").as_bytes());
        }
        core.process("\x1b[31m한글 red\x1b[m prompt> ".as_bytes());
        let mut client = restored(&mut core);

        assert_eq!(client.screen().contents(), core.screen().contents());
        assert_eq!(
            client.screen().cursor_position(),
            core.screen().cursor_position()
        );
        assert_eq!(scrollback_text(&mut client), scrollback_text(&mut core));
        assert_eq!(scrollback_text(&mut core).len(), 8);
        let (row, _) = core.screen().cursor_position();
        assert_eq!(
            client.screen().cell(row, 0).unwrap().fgcolor(),
            vt100::Color::Idx(1),
            "colors survive"
        );
    }

    #[test]
    fn a_short_screen_has_no_scrollback_to_send() {
        let mut core = parser(10, 40);
        core.process(b"PS C:\\> ");
        let mut client = restored(&mut core);
        assert_eq!(client.screen().contents(), core.screen().contents());
        assert!(scrollback_text(&mut client).is_empty());
    }

    #[test]
    fn the_alternate_screen_and_input_modes_come_back() {
        let mut core = parser(6, 30);
        core.process(b"before\r\n\x1b[?1049h\x1b[Hfull screen app\x1b[?2004h\x1b[?1h");
        let client = restored(&mut core);
        assert!(client.screen().alternate_screen());
        assert_eq!(client.screen().contents(), core.screen().contents());
        assert!(client.screen().bracketed_paste());
        assert!(client.screen().application_cursor());
    }

    #[test]
    fn the_parser_view_is_left_on_the_live_screen() {
        let mut core = parser(3, 20);
        for i in 0..10 {
            core.process(format!("{i}\r\n").as_bytes());
        }
        let _ = restore_bytes(&mut core);
        assert_eq!(core.screen().scrollback(), 0);
    }
}
