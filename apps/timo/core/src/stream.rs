//! The PTY output on its way to the windows and to the core's screen state.
//!
//! 1. `SevenBit` rewrites the C1 controls a program may send as UTF-8 (U+0080 to U+009F) into
//!    7-bit forms that xterm.js reads the same way. vt100 reads U+009B as a character and
//!    xterm.js as the start of a control sequence; after the rewrite both read the same bytes
//!    the same way. It also holds back a character that a read ends inside until the rest of
//!    it comes: xterm.js 6.0.0 drops a character cut after its second byte, so the windows and
//!    the record get only whole characters, and read the same text however the output was
//!    cut. Everything after this step (windows, record, screen state) gets these bytes.
//! 2. `Held` decides how much of the output the screen state may read now. A read can end
//!    inside a control sequence, and the screen state is copied (for a checkpoint of the
//!    record, `restore`) only at a place where nothing is unfinished. The windows get every
//!    byte at once; only the screen state waits.
//! 3. `alternate_switches` finds where the output switches to the alternate screen, read by
//!    the same parser vt100 uses, so `restore::Screens` can copy the normal screen first.
//! 4. `pieces` cuts output into frames between characters, for the same reason as 1.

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

/// Rewrites C1 controls sent as UTF-8 (0xC2 0x80 to 0xC2 0x9F), and holds back a character
/// a read ends inside until its next read.
///
/// Only bytes that can still become one valid UTF-8 character are held: a lead byte and the
/// bytes UTF-8 allows after it, fewer than it needs. Any other byte goes on at once, as it is.
/// When the output ends, `finish` sends what is held as it is, so no byte is lost.
#[derive(Debug, Default)]
pub struct SevenBit {
    /// The start of a character the last read ended inside (at most three bytes).
    carry: Vec<u8>,
}

impl SevenBit {
    /// The bytes to send on: whole characters only, C1 controls rewritten.
    pub fn convert(&mut self, read: &[u8]) -> Vec<u8> {
        let mut data = std::mem::take(&mut self.carry);
        data.extend_from_slice(read);
        let whole = whole_characters(&data);
        // A character not finished yet shows nothing until the rest comes, here or in a
        // terminal.
        self.carry = data.split_off(whole);
        rewrite_c1(&data)
    }

    /// The output has ended: what is still held goes on as it is.
    pub fn finish(&mut self) -> Vec<u8> {
        rewrite_c1(&std::mem::take(&mut self.carry))
    }
}

/// How many bytes of `bytes` end between characters: all of them, unless they end with the
/// start of a valid UTF-8 character, which is then left out.
fn whole_characters(bytes: &[u8]) -> usize {
    let len = bytes.len();
    // An unfinished character has at most three bytes.
    for back in 1..=len.min(3) {
        let at = len - back;
        if unfinished_character(&bytes[at..]) {
            return at;
        }
        // No earlier byte can start a character that runs through this one.
        if !is_continuation(bytes[at]) {
            break;
        }
    }
    len
}

/// Whether `bytes` is the start of a valid UTF-8 character and not all of it: a lead byte,
/// then only the bytes UTF-8 allows after that lead (RFC 3629 4: no overlong forms, no
/// surrogates, nothing past U+10FFFF).
fn unfinished_character(bytes: &[u8]) -> bool {
    let Some((&lead, rest)) = bytes.split_first() else {
        return false;
    };
    let (needed, second) = match lead {
        0xc2..=0xdf => (2, 0x80..=0xbf),
        0xe0 => (3, 0xa0..=0xbf),
        0xe1..=0xec | 0xee..=0xef => (3, 0x80..=0xbf),
        0xed => (3, 0x80..=0x9f),
        0xf0 => (4, 0x90..=0xbf),
        0xf1..=0xf3 => (4, 0x80..=0xbf),
        0xf4 => (4, 0x80..=0x8f),
        _ => return false,
    };
    bytes.len() < needed
        && rest.first().is_none_or(|byte| second.contains(byte))
        && rest.iter().skip(1).all(|&byte| is_continuation(byte))
}

/// A byte in the middle of a UTF-8 character: 10xxxxxx.
fn is_continuation(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

fn rewrite_c1(data: &[u8]) -> Vec<u8> {
    if !data.contains(&0xc2) {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len() + 8);
    let mut bytes = data.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match bytes.peek() {
            Some(&next) if byte == 0xc2 && (0x80..=0x9f).contains(&next) => {
                bytes.next();
                out.extend_from_slice(seven_bit(next));
            }
            _ => out.push(byte),
        }
    }
    out
}

/// `bytes` in pieces of at most `max` bytes, each cut between UTF-8 characters (see
/// `SevenBit`). Where the bytes are not UTF-8, a piece is cut at `max`.
pub fn pieces(bytes: &[u8], max: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while rest.len() > max {
        let mut cut = max;
        while cut + 3 > max && cut > 0 && is_continuation(rest[cut]) {
            cut -= 1;
        }
        if cut == 0 || is_continuation(rest[cut]) {
            cut = max;
        }
        let (piece, after) = rest.split_at(cut);
        out.push(piece);
        rest = after;
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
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
/// and starts a new one), or at the first byte of a character the data ends inside, which
/// can only be among its last four bytes. Places in the new bytes are tried from the end. If
/// none is found, nothing is cut: the screen state then waits for more, which is always safe.
/// Characters inside an unfinished title are never tried, so a finished query before such a
/// title is read at once.
fn cut_point(data: &[u8], old: usize) -> usize {
    if ends_clean(data) {
        return data.len();
    }
    let len = data.len();
    data.iter()
        .enumerate()
        .skip(old)
        .rev()
        .filter(|&(at, &byte)| byte == 0x1b || (byte >= 0xc0 && len - at <= 4))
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
    fn only_what_can_still_become_a_character_is_held() {
        let mut seven = SevenBit::default();
        // Bytes that cannot start a character, or a lead with a byte UTF-8 does not allow
        // after it, go on at once.
        for bytes in [
            &b"a\xf5"[..],
            b"a\xff",
            b"a\xc0",
            b"a\xc1",
            b"a\xf8",
            b"a\x80",
            b"a\xe0\x80",
            b"a\xed\xa0",
            b"a\xf0\x80",
            b"a\xf4\x90",
            b"a\xe4\x41",
        ] {
            assert_eq!(seven.convert(bytes), bytes, "{bytes:x?}");
            assert_eq!(seven.finish(), b"", "{bytes:x?}");
        }
        // The start of a valid character waits for the rest.
        for bytes in [
            &b"\xc2"[..],
            b"\xdf",
            b"\xe0\xa0",
            b"\xed\x9f",
            b"\xe4\xb8",
            b"\xf0\x90",
            b"\xf4\x8f\xbf",
        ] {
            let read = [b"a", bytes].concat();
            assert_eq!(seven.convert(&read), b"a", "{bytes:x?}");
            assert_eq!(seven.finish(), bytes, "{bytes:x?}");
        }
    }

    #[test]
    fn what_is_held_when_the_output_ends_goes_on_as_it_is() {
        let mut seven = SevenBit::default();
        assert_eq!(seven.convert(b"ok\xe4\xb8"), b"ok");
        assert_eq!(seven.convert(b""), b"");
        assert_eq!(seven.finish(), b"\xe4\xb8");
        assert_eq!(seven.finish(), b"");
        // A held byte followed by one that cannot finish it goes on with that byte.
        assert_eq!(seven.convert(b"\xc2"), b"");
        assert_eq!(seven.convert(b"z"), b"\xc2z");
        assert_eq!(seven.finish(), b"");
    }

    #[test]
    fn every_piece_sent_on_ends_between_characters() {
        // 3- and 4-byte characters, a C1 control, and a character next to an escape.
        let text = "퀀텀Z 🫠é\u{9b}6n한\x1b[m".as_bytes();
        let mut whole = SevenBit::default();
        let expected = whole.convert(text);
        for split in 0..=text.len() {
            let mut seven = SevenBit::default();
            let first = seven.convert(&text[..split]);
            let second = seven.convert(&text[split..]);
            assert!(std::str::from_utf8(&first).is_ok(), "split at {split}");
            assert!(std::str::from_utf8(&second).is_ok(), "split at {split}");
            assert_eq!([first, second].concat(), expected, "split at {split}");
        }
        // One byte at a time: nothing is lost either.
        let mut seven = SevenBit::default();
        let mut sent = Vec::new();
        for byte in text {
            let piece = seven.convert(std::slice::from_ref(byte));
            assert!(std::str::from_utf8(&piece).is_ok());
            sent.extend(piece);
        }
        assert_eq!(sent, expected);
    }

    #[test]
    fn pieces_are_cut_between_characters() {
        let text = "가나다🫠라".repeat(7);
        let bytes = text.as_bytes();
        for max in 4..=20 {
            let cut = pieces(bytes, max);
            assert_eq!(cut.concat(), bytes, "max {max}");
            for piece in &cut {
                assert!(piece.len() <= max, "max {max}");
                assert!(std::str::from_utf8(piece).is_ok(), "max {max}: {piece:?}");
            }
        }
        // Bytes that are not UTF-8 are cut at the limit.
        let odd = [0x80u8; 10];
        assert_eq!(pieces(&odd, 4), vec![&odd[..4], &odd[4..8], &odd[8..]]);
        assert!(pieces(b"", 4).is_empty());
    }

    #[test]
    fn a_finished_query_before_an_unfinished_title_is_read_at_once() {
        let mut read = b"ok\x1b[6n".to_vec();
        read.extend_from_slice(b"\x1b]0;");
        read.extend("한글 제목".repeat(10).as_bytes());
        let mut held = Held::default();
        let (ready, cancelled) = held.pass(&read);
        assert!(!cancelled);
        assert_eq!(ready, b"ok\x1b[6n");
        let (ready, _) = held.pass(b"\x07");
        assert_eq!(ready.len(), read.len() - 6 + 1);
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
