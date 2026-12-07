//! Answers to terminal queries, from the core's own screen state.
//!
//! Programs ask the terminal questions and some wait for the answer: on Windows, ConPTY asks
//! for the cursor position (`ESC [ 6 n`) as soon as the shell starts and shows nothing until
//! it gets one. The core answers the four queries below whether a window is attached or not,
//! and the window's xterm.js leaves them unanswered (`src/terminal.ts`). One side answers, so
//! a query is answered exactly once, also when the window closes right after it.

/// Collects the answers to queries seen while parsing output.
#[derive(Debug, Default)]
pub struct Replies {
    pending: Vec<u8>,
}

impl Replies {
    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        // A second intermediate makes it another sequence (`CSI > 0 $ c` is not DA2).
        if i2.is_some() {
            return;
        }
        let first = params
            .first()
            .and_then(|param| param.first())
            .copied()
            .unwrap_or(0);
        match (i1, c, first) {
            // Cursor position report, 1-based.
            (None, 'n', 6) => {
                let (row, col) = screen.cursor_position();
                self.pending
                    .extend_from_slice(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
            }
            // Status report: OK.
            (None, 'n', 5) => self.pending.extend_from_slice(b"\x1b[0n"),
            // Primary and secondary device attributes, the same answers xterm.js gives.
            (None, 'c', 0) => self.pending.extend_from_slice(b"\x1b[?1;2c"),
            (Some(b'>'), 'c', 0) => self.pending.extend_from_slice(b"\x1b[>0;276;0c"),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use super::*;

    fn parser() -> vt100::Parser<Replies> {
        vt100::Parser::new_with_callbacks(
            NonZeroU16::new(10).unwrap(),
            NonZeroU16::new(40).unwrap(),
            0,
            Replies::default(),
        )
    }

    #[test]
    fn the_cursor_position_is_reported_where_the_query_was() {
        let mut parser = parser();
        parser.process(b"\x1b[3;5H\x1b[6n\x1b[1;1H");
        assert_eq!(parser.callbacks_mut().take(), b"\x1b[3;5R");
        assert!(parser.callbacks_mut().take().is_empty());
    }

    #[test]
    fn status_and_device_attributes_are_answered() {
        let mut parser = parser();
        parser.process(b"\x1b[5n\x1b[c\x1b[>c");
        assert_eq!(
            parser.callbacks_mut().take(),
            b"\x1b[0n\x1b[?1;2c\x1b[>0;276;0c"
        );
    }

    #[test]
    fn other_sequences_get_no_answer() {
        let mut parser = parser();
        parser.process(b"hello\x1b[31m\x1b[2J\x1b[?25l");
        assert!(parser.callbacks_mut().take().is_empty());
        // With another intermediate after the first, or a private marker, they are other
        // sequences: xterm.js leaves them too.
        parser.process(b"\x1b[>0$c\x1b[?6n\x1b[>6n\x1b[=c\x1b[6$n");
        assert!(parser.callbacks_mut().take().is_empty());
    }
}
