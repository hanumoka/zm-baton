//! The PTY output on its way to the windows and to the core's screen state.
//!
//! 1. `SevenBit` rewrites the C1 controls a program may send as UTF-8 (U+0080 to U+009F) into
//!    7-bit forms that xterm.js reads the same way. vt100 reads U+009B as a character and
//!    xterm.js as the start of a control sequence; after the rewrite both read the same bytes
//!    the same way. Everything after this step (windows, record, screen state) gets the
//!    rewritten bytes.
//! 2. `Held` decides how much of the output the screen state may read now. A read can end
//!    inside a character or a control sequence, and the screen state is copied (for a
//!    checkpoint of the record, `restore`) only at a place where nothing is unfinished. The
//!    windows get every byte at once; only the screen state waits.
//! 3. `alternate_switches` finds where the output switches to the alternate screen, read by
//!    the same parser vt100 uses, so `restore::Screens` can copy the normal screen first.

/// A sequence still unfinished after this many bytes is dropped (see `Held::pass`).
const MAX_TAIL: usize = 1024 * 1024;
/// How many places in a read are tried, from its end, as the start of an unfinished tail.
const MAX_TRIES: usize = 16;
/// CAN: every parser drops the sequence it is in and goes back to plain text.
pub const CANCEL: &[u8] = b"\x18";

/// The 7-bit form xterm.js reads like this C1 control (its `VT500_TRANSITION_TABLE` and
/// `InputHandler`):
/// - IND, NEL, HTS have actions; the ESC form has the same one.
/// - DCS, SOS, CSI, OSC, PM, APC start a sequence; the ESC form starts the same one.
/// - ST ends a string; ESC \ ends it the same way.
/// - Every other one does nothing but drop the sequence in progress, as CAN does.
///
/// Every form but ST starts with CAN, because a C1 control drops whatever sequence was in
/// progress, where a bare ESC would end a string as if it had been finished.
fn seven_bit(c1: u8) -> &'static [u8] {
    match c1 {
        0x84 => b"\x18\x1bD",
        0x85 => b"\x18\x1bE",
        0x88 => b"\x18\x1bH",
        0x90 => b"\x18\x1bP",
        0x98 => b"\x18\x1bX",
        0x9b => b"\x18\x1b[",
        0x9c => b"\x1b\\",
        0x9d => b"\x18\x1b]",
        0x9e => b"\x18\x1b^",
        0x9f => b"\x18\x1b_",
        _ => CANCEL,
    }
}

/// Rewrites C1 controls sent as UTF-8 (0xC2 0x80 to 0xC2 0x9F) across reads.
#[derive(Debug, Default)]
pub struct SevenBit {
    /// A 0xC2 that ended the last read.
    carry: bool,
}

impl SevenBit {
    pub fn convert(&mut self, read: &[u8]) -> Vec<u8> {
        if !self.carry && !read.contains(&0xc2) {
            return read.to_vec();
        }
        let mut out = Vec::with_capacity(read.len() + 8);
        let mut after_c2 = std::mem::take(&mut self.carry);
        for &byte in read {
            if after_c2 {
                after_c2 = false;
                if (0x80..=0x9f).contains(&byte) {
                    out.extend_from_slice(seven_bit(byte));
                    continue;
                }
                out.push(0xc2);
            }
            if byte == 0xc2 {
                after_c2 = true;
            } else {
                out.push(byte);
            }
        }
        // 0xC2 alone shows nothing until its next byte comes, here or in a terminal.
        self.carry = after_c2;
        out
    }
}

/// The output the screen state has not read yet, because it ends inside a character or a
/// control sequence.
#[derive(Debug, Default)]
pub struct Held {
    tail: Vec<u8>,
}

impl Held {
    /// Adds `read` and returns what the screen state may read now: everything up to the
    /// last place where nothing is unfinished. The rest waits for the next read.
    ///
    /// If what waits grows past 1 MiB, it is returned with CAN after it and `true`: the
    /// caller sends CAN to the windows and the record too, so every parser drops that
    /// sequence at the same place.
    pub fn pass(&mut self, read: &[u8]) -> (Vec<u8>, bool) {
        let old = self.tail.len();
        let mut data = std::mem::take(&mut self.tail);
        data.extend_from_slice(read);
        let cut = cut_point(&data, old);
        self.tail = data.split_off(cut);
        if self.tail.len() > MAX_TAIL {
            data.append(&mut self.tail);
            data.extend_from_slice(CANCEL);
            return (data, true);
        }
        (data, false)
    }

    /// What the screen state has not read yet.
    pub fn tail(&self) -> &[u8] {
        &self.tail
    }
}

/// Where `data` may be cut. `data` starts with nothing unfinished, and its first `old` bytes
/// were found unfinished before.
///
/// An unfinished tail starts at an escape (an escape inside any sequence ends that sequence
/// and starts a new one) or at the first byte of a character. Places in the new bytes are
/// tried from the end. If none is found, nothing is cut: the screen state then waits for
/// more, which is always safe.
fn cut_point(data: &[u8], old: usize) -> usize {
    if ends_clean(data) {
        return data.len();
    }
    data.iter()
        .enumerate()
        .skip(old)
        .rev()
        .filter(|(_, byte)| **byte == 0x1b || **byte >= 0xc0)
        .take(MAX_TRIES)
        .map(|(at, _)| at)
        .find(|&at| ends_clean(&data[..at]))
        .unwrap_or(0)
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

/// Where `bytes` switch to the alternate screen: the index of the final `h` of each
/// `CSI ? … h` with a parameter that is exactly 47 or 1049, the test vt100's `decset` makes,
/// as vte reads the parameters (so `01049` counts). `bytes` starts and ends with nothing
/// unfinished (see `Held`).
pub fn alternate_switches(bytes: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    if !bytes.windows(2).any(|pair| pair == b"\x1b[") {
        return found;
    }
    let mut parser = vte::Parser::new();
    let mut finder = Switches::default();
    for (at, byte) in bytes.iter().enumerate() {
        parser.advance(&mut finder, std::slice::from_ref(byte));
        if std::mem::take(&mut finder.found) {
            found.push(at);
        }
    }
    found
}

#[derive(Default)]
struct Switches {
    found: bool,
}

impl vte::Perform for Switches {
    fn csi_dispatch(&mut self, params: &vte::Params, intermediates: &[u8], _: bool, c: char) {
        if c == 'h'
            && intermediates.first() == Some(&b'?')
            && params.iter().any(|param| param == [47] || param == [1049])
        {
            self.found = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass_in_two(bytes: &[u8], split: usize) -> (Vec<u8>, Vec<u8>) {
        let mut held = Held::default();
        let (first, _) = held.pass(&bytes[..split]);
        let (second, _) = held.pass(&bytes[split..]);
        (first, second)
    }

    #[test]
    fn nothing_is_lost_or_reordered_at_any_split() {
        let samples: [&[u8]; 5] = [
            "한글 prompt> ".as_bytes(),
            b"\x1b[31mX\x1b[m done",
            b"\x1b]0;title\x07after\x1b]2;t\x1b\\x",
            b"a\x1b[1;2Hb\x1bPq#0\x1b\\c",
            b"a\x1b[1\n2Hb",
        ];
        for bytes in samples {
            for split in 0..=bytes.len() {
                let (first, second) = pass_in_two(bytes, split);
                assert_eq!([first, second].concat(), bytes, "split at {split}");
            }
        }
    }

    #[test]
    fn a_half_character_or_sequence_waits() {
        let han = "한".as_bytes();
        assert_eq!(pass_in_two(han, 1), (Vec::new(), han.to_vec()));
        assert_eq!(pass_in_two(han, 2), (Vec::new(), han.to_vec()));
        let red = b"X\x1b[31mY";
        assert_eq!(pass_in_two(red, 3), (b"X".to_vec(), b"\x1b[31mY".to_vec()));
        let title = b"X\x1b]0;title\x07";
        assert_eq!(pass_in_two(title, 6).0, b"X");
        // A line feed inside an unfinished sequence waits with it.
        assert_eq!(pass_in_two(b"a\x1b[1\n2H", 5).0, b"a");
    }

    #[test]
    fn a_long_title_waits_whole_and_is_never_cut_inside() {
        let mut title = b"\x1b]0;".to_vec();
        title.extend("한".repeat(20_000).as_bytes());
        let mut held = Held::default();
        let (ready, cancelled) = held.pass(&title);
        assert!(ready.is_empty() && !cancelled);
        let (ready, cancelled) = held.pass(b"\x07X");
        assert!(!cancelled);
        assert_eq!(ready.len(), title.len() + 2);
        assert!(held.tail().is_empty());
    }

    #[test]
    fn a_sequence_that_never_ends_is_dropped_with_can() {
        let mut held = Held::default();
        assert!(held.pass(b"\x1b]0;").0.is_empty());
        let (ready, cancelled) = held.pass(&vec![b'x'; MAX_TAIL]);
        assert!(cancelled);
        assert_eq!(ready.len(), MAX_TAIL + 4 + 1);
        assert_eq!(ready.last(), Some(&0x18));
        assert!(held.tail().is_empty());
        assert!(ends_clean(&ready), "nothing is left unfinished");
    }

    #[test]
    fn c1_controls_become_their_7_bit_forms_across_reads() {
        let mut seven = SevenBit::default();
        assert_eq!(seven.convert("a\u{9b}6n".as_bytes()), b"a\x18\x1b[6n");
        assert_eq!(seven.convert(b"x\xc2"), b"x");
        assert_eq!(seven.convert(b"\x9d0;t\xc2\x9c"), b"\x18\x1b]0;t\x1b\\");
        assert_eq!(seven.convert("\u{85}\u{99}".as_bytes()), b"\x18\x1bE\x18");
        // Other characters that start with 0xC2 stay as they are.
        assert_eq!(seven.convert("\u{a0}é".as_bytes()), "\u{a0}é".as_bytes());
        assert_eq!(seven.convert(b"\xc2"), b"");
        assert_eq!(seven.convert(b"\xa9"), "\u{a9}".as_bytes());
    }

    #[test]
    fn every_c1_control_leaves_the_parser_where_xterm_js_does() {
        // In plain text: CSI and OSC start a sequence, the others leave plain text.
        for c1 in 0x80u8..=0x9f {
            let form = seven_bit(c1);
            let starts = matches!(c1, 0x90 | 0x98 | 0x9b | 0x9d | 0x9e | 0x9f);
            assert_eq!(!ends_clean(form), starts, "{c1:#x}");
        }
    }

    #[test]
    fn switches_to_the_alternate_screen_are_found_as_vt100_reads_them() {
        let bytes = b"a\x1b[?1049hb\x1b[?25;47hc\x1b[?1049ld\x1b[?2004h\x1b[?1047h\x1b[?01049h";
        let finals: Vec<u8> = alternate_switches(bytes)
            .iter()
            .map(|&at| bytes[at])
            .collect();
        assert_eq!(finals, b"hhh");
        assert_eq!(alternate_switches(bytes), vec![8, 18, 53]);
        assert!(alternate_switches(b"\x1b[?10490h\x1b[1049h\x1b[?1049:1h").is_empty());
    }
}
