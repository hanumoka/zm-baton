//! Where the PTY output may be cut, and where it switches to the alternate screen.
//!
//! A read from the PTY can end inside a character (the first byte of `한`) or inside a control
//! sequence (`ESC [ 3`). A window that attaches gets the screen state taken between two
//! reads. If the screen parser held half a sequence at that moment, the window would get a
//! screen without it and then the rest of the sequence alone, and draw something else.
//!
//! So the core holds back an unfinished tail:
//! 1. Join the held-back bytes and the new read.
//! 2. Find the last place where a parser that starts at the first byte has nothing
//!    unfinished: no half character, no open sequence.
//! 3. Pass the bytes up to that place on, to the screen state and the windows. Keep the rest
//!    for the next read.
//!
//! A tail longer than 64 KiB is passed on anyway, so a sequence that never ends cannot hold
//! the output back for ever.

const MAX_TAIL: usize = 64 * 1024;
/// How many places, from the end, are tried as the start of the unfinished tail.
const MAX_TRIES: usize = 16;

/// The bytes held back between reads.
#[derive(Debug, Default)]
pub struct Held {
    tail: Vec<u8>,
}

impl Held {
    /// The bytes that may be passed on now, after `read`.
    pub fn pass(&mut self, read: &[u8]) -> Vec<u8> {
        let mut data = std::mem::take(&mut self.tail);
        data.extend_from_slice(read);
        let cut = cut_point(&data);
        self.tail = data.split_off(cut);
        if self.tail.len() > MAX_TAIL {
            data.append(&mut self.tail);
        }
        data
    }
}

/// Where `data`, which starts with nothing unfinished, may be cut.
fn cut_point(data: &[u8]) -> usize {
    if ends_clean(data) {
        return data.len();
    }
    // The unfinished tail starts at an escape or at the first byte of a character, and
    // nothing before it is unfinished.
    data.iter()
        .enumerate()
        .rev()
        .filter(|(_, byte)| **byte == 0x1b || **byte >= 0xc0)
        .take(MAX_TRIES)
        .map(|(at, _)| at)
        .find(|&at| ends_clean(&data[..at]))
        .unwrap_or(data.len())
}

/// Whether a parser that reads `bytes` from the start is left with nothing unfinished.
/// Checked by reading one more `a`: only then is it printed as `a` and nothing else.
fn ends_clean(bytes: &[u8]) -> bool {
    let mut parser = vte::Parser::new();
    parser.advance(&mut Probe::default(), bytes);
    let mut probe = Probe::default();
    parser.advance(&mut probe, b"a");
    probe.actions == 1 && probe.printed_a
}

#[derive(Default)]
struct Probe {
    actions: usize,
    printed_a: bool,
}

impl vte::Perform for Probe {
    fn print(&mut self, c: char) {
        self.actions += 1;
        self.printed_a = c == 'a';
    }
    fn execute(&mut self, _byte: u8) {
        self.actions += 1;
    }
    fn hook(&mut self, _: &vte::Params, _: &[u8], _: bool, _: char) {
        self.actions += 1;
    }
    fn put(&mut self, _byte: u8) {
        self.actions += 1;
    }
    fn unhook(&mut self) {
        self.actions += 1;
    }
    fn osc_dispatch(&mut self, _: &[&[u8]], _: bool) {
        self.actions += 1;
    }
    fn csi_dispatch(&mut self, _: &vte::Params, _: &[u8], _: bool, _: char) {
        self.actions += 1;
    }
    fn esc_dispatch(&mut self, _: &[u8], _: bool, _: u8) {
        self.actions += 1;
    }
}

/// Where `bytes` switch to the alternate screen: the index of the escape of each
/// `ESC [ ? … h` whose parameters include 47 or 1049, the two the screen parser (vt100)
/// switches on. `bytes` holds only finished sequences (see `Held`).
pub fn alternate_entries(bytes: &[u8]) -> Vec<usize> {
    const START: &[u8] = b"\x1b[?";
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(offset) = bytes[from..].windows(START.len()).position(|w| w == START) {
        let at = from + offset;
        let params_start = at + START.len();
        let params_end = bytes[params_start..]
            .iter()
            .position(|b| !(b.is_ascii_digit() || *b == b';'))
            .map_or(bytes.len(), |n| params_start + n);
        if bytes.get(params_end) == Some(&b'h')
            && bytes[params_start..params_end]
                .split(|b| *b == b';')
                .any(|param| param == b"47" || param == b"1049")
        {
            found.push(at);
        }
        from = params_start;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass_in_two(bytes: &[u8], split: usize) -> (Vec<u8>, Vec<u8>) {
        let mut held = Held::default();
        let first = held.pass(&bytes[..split]);
        let second = held.pass(&bytes[split..]);
        (first, second)
    }

    #[test]
    fn nothing_is_lost_or_reordered_at_any_split() {
        let samples: [&[u8]; 4] = [
            "한글 prompt> ".as_bytes(),
            b"\x1b[31mX\x1b[m done",
            b"\x1b]0;title\x07after\x1b]2;t\x1b\\x",
            b"a\x1b[1;2Hb\x1bPq#0\x1b\\c",
        ];
        for bytes in samples {
            for split in 0..=bytes.len() {
                let (first, second) = pass_in_two(bytes, split);
                assert_eq!([first, second].concat(), bytes, "split at {split}");
            }
        }
    }

    #[test]
    fn a_half_character_or_sequence_is_held_back() {
        let han = "한".as_bytes();
        assert_eq!(pass_in_two(han, 1), (Vec::new(), han.to_vec()));
        assert_eq!(pass_in_two(han, 2), (Vec::new(), han.to_vec()));
        let red = b"X\x1b[31mY";
        assert_eq!(pass_in_two(red, 3), (b"X".to_vec(), b"\x1b[31mY".to_vec()));
        let title = b"X\x1b]0;title\x07";
        assert_eq!(pass_in_two(title, 6).0, b"X");
    }

    #[test]
    fn a_tail_that_never_ends_is_passed_on_after_64_kib() {
        let mut held = Held::default();
        assert!(held.pass(b"\x1b]0;").is_empty());
        let long = vec![b'x'; MAX_TAIL];
        assert_eq!(held.pass(&long).len(), MAX_TAIL + 4);
    }

    #[test]
    fn switches_to_the_alternate_screen_are_found() {
        let bytes = b"a\x1b[?1049hb\x1b[?25;47hc\x1b[?1049ld\x1b[?2004h\x1b[?1047h";
        assert_eq!(alternate_entries(bytes), vec![1, 10]);
        assert!(alternate_entries(b"\x1b[?10490h\x1b[?1049").is_empty());
    }
}
