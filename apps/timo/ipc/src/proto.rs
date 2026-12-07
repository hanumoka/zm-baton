//! Messages on the channel.
//!
//! Each frame is length-delimited (tokio-util's 4-byte big-endian length prefix). The first
//! byte of the body says what follows:
//! - 0: a control message as JSON (`Control`). Unknown fields are ignored and an unknown
//!   `type` reads as `Control::Unknown`, so either side can add messages later.
//! - 1: keyboard input bytes, client to core.
//! - 2: terminal output bytes, core to client.
//!
//! Terminal bytes travel as they are; JSON is only for the small control messages.

use std::io;

use bytes::{BufMut, Bytes, BytesMut};
use serde::{Deserialize, Serialize};
use tokio_util::codec::{Decoder, Encoder, LengthDelimitedCodec};

/// Version of this protocol. Each side refuses a peer that sends another version, in the
/// handshake, before anything else is read: a window and a core of different versions never
/// exchange a request.
///
/// 2: the core sends its record of the output on attach (`Attached`, `Resized`, `Live`) instead
/// of a redrawn screen, `Attach` no longer sizes the terminal, the core tells every client when
/// the size changes (`Resized`), and `ShellStarted` follows every restart.
///
/// 3: `Shutdown` names what the person agreed to end (a version 2 core read it without that,
/// and ended whatever ran). `ShellExited` comes only when the OS has said the shell ended and
/// every byte the terminal gave has been sent, at its place among the output, also within the
/// record. `Error` also tells of a shell whose output or end can no longer be read.
///
/// 4: `Shutdown` carries nothing: quitting always asks first, and agreeing ends everything
/// that runs in the terminal (zm-docs DEC-0300). The core no longer answers
/// `ProgramsChanged`. A version 3 window would send what was agreed, which a version 4 core
/// would not check.
///
/// 5: the core tells the request to quit whether it read the output to its end (`Finished`),
/// and the window process holds a mutex of its own in the Windows session. A version 4 window
/// does not hold it: one could attach beside a version 5 window, and the quit of one would end
/// the terminal under the other (round 12 of the PR #64 review, finding 149).
///
/// 6: once the core accepted a request to end its terminal, it attaches no window and answers
/// `Attach` with `ATTACH_WHILE_ENDING` (round 13, finding 156). A version 5 core attaches
/// one, which then gets the last output only for the half second the core gives its
/// connections at its end, so a window of this build must not use it (round 14, finding 166).
/// A version 5 window, which shows that answer in English, is refused too.
///
/// 7: the core reads the next request while it lists what runs, so a `Shutdown` sent behind a
/// slow `QueryPrograms` takes the end when it comes, and the window process remembers a core
/// it asked to end and does not attach to it again, also before that core read the request
/// (round 15, finding 177). Version 6 was two builds. The window of `f45f8bf` does not
/// remember it: it could attach again to a core that had not read its request yet and lose
/// the last output (round 16, finding 188). The window of `75d86bd` does, for as long as its
/// process runs. The number does not tell them apart, so both are refused (round 17, finding
/// 206).
///
/// 8: once the terminal ended, the core tells each client attached that it has had all of the
/// output (`Ended`), and exits only once each one closed its connection, with no time limit.
/// So a window that attached before the core read a request to end gets the last output too,
/// also when it is a new window process that does not know of the request (round 17,
/// finding 197). A version 7 window does not close its connection on `Ended`: the core would
/// wait for it until that window went.
///
/// 9: the core counts a window it waits for from its request to attach. The version 8 core of
/// `fcbe18f` counted it once attached: an end taken in between did not wait for it, and it got
/// 65,536 of 1,048,589 bytes (round 18, finding 207). The version 8 core of `e0f5439` counts
/// it from the request; the number does not tell the two apart, so a window of this build
/// refuses both (round 19, finding 215). A version 8 window is refused too: the window of
/// `fcbe18f` skipped the last size change when its connection ended (round 18, finding 208).
///
/// 10: once the shell ended with all of its output, the core keeps a size asked for for the
/// next shell, and the last screen stays at the size it was written at. A version 9 core
/// recorded the size and sent it to every window, which dropped the lines below the cursor
/// (round 20, finding 224). A version 9 window writes Timo's notices into the terminal, over
/// the lines below the cursor (finding 225); this build shows them under the terminal.
///
/// 11: the core keeps a size asked for for the next shell from the moment the OS said the shell
/// ended, also while a program the shell left holds the console, and keeps the size asked for
/// last when the console refuses it. A version 10 core applied it to that console, which drew
/// the screen again smaller, and every window lost the last lines; and a size the closing
/// console refused was forgotten, so the next shell started at the old size (round 21,
/// findings 232 and 233).
///
/// 12: the core answers a `Restart` that failed with `RestartFailed`, no longer with `Error`.
/// A window took the `Error` of a size it asked for before for the answer to its `Restart`:
/// it said the new shell could not be started, while the restart went on (round 22,
/// finding 245).
pub const PROTOCOL_VERSION: u32 = 12;

/// The message of the `Error` a core answers `Attach` with once it accepted a request to end
/// its terminal: the window would only see the terminal end, so it is told why instead and
/// gets nothing more (round 13 of the PR #64 review, finding 156). The window says it in its
/// own words.
pub const ATTACH_WHILE_ENDING: &str =
    "the terminal is being ended: Timo does not attach to it any more";

/// Largest frame either side accepts. Output is sent in chunks well below this.
pub const MAX_FRAME_LEN: usize = 4 * 1024 * 1024;

const KIND_CONTROL: u8 = 0;
const KIND_INPUT: u8 = 1;
const KIND_OUTPUT: u8 = 2;

#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    Control(Control),
    Input(Bytes),
    Output(Bytes),
    /// A frame kind this build does not know. Receivers ignore it.
    Unknown(u8),
}

/// A program running under the terminal's shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramInfo {
    pub pid: u32,
    pub name: String,
    /// When the process started, as Windows records it (100 ns steps since 1601), to tell it
    /// from a later process with the same pid.
    pub start_time: u64,
}

/// Programs running in the terminal besides the shell (zm-docs DEC-0290 2, DEC-0300).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Programs {
    /// False when the core could not find out.
    pub known: bool,
    pub programs: Vec<ProgramInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Control {
    /// Client to core, first message.
    Hello { protocol: u32, client: String },
    /// Core to client, answer to `Hello`.
    Welcome { protocol: u32, core_pid: u32 },
    /// Client to core: send the record of the output, then the live output. Does not change
    /// the terminal's size; the client sends `Resize` once the record has been read.
    Attach {},
    /// Core to client, answer to `Attach`: reset the terminal and size it to this. The record
    /// follows as output frames and `Resized`, then `Live`.
    Attached { cols: u16, rows: u16 },
    /// Core to client: the terminal has this size from here on. Sent within the record and
    /// live, at the same place in the output for every client, so a window changes its size
    /// only when told and not when it asks.
    Resized { cols: u16, rows: u16 },
    /// Core to client: the record has been sent; what follows is live.
    Live,
    /// Client to core: the client's window has room for this size. The core answers every
    /// client with `Resized` if the size changes.
    Resize { cols: u16, rows: u16 },
    /// Client to core: start a new shell after the last one ended. The core answers
    /// `ShellStarted`, or `RestartFailed` if no shell could be started.
    Restart,
    /// Core to client: a new shell runs; output from it follows.
    ShellStarted,
    /// Core to client, answer to its `Restart`: no shell could be started, and why. Only that
    /// request is answered so, and the client tells it from the `Error` of a request it sent
    /// before (round 22 of the PR #64 review, finding 245).
    RestartFailed { message: String },
    /// Core to client: the OS said the shell ended, and the terminal has no more output: every
    /// byte of it has been sent before this. `code` is None if the OS did not give an exit
    /// code. Sent at its place among the output, live and within the record, so a window that
    /// attaches later reads it where a window that stayed attached did.
    ShellExited { code: Option<u32> },
    /// Client to core: which programs are running besides the shell.
    QueryPrograms,
    /// Core to client, answer to `QueryPrograms`.
    Programs(Programs),
    /// Client to core: end the terminal, everything that runs in it, and the core. The window
    /// sends it only after the person agreed (zm-docs DEC-0300).
    Shutdown,
    /// Core to client, answer to `Shutdown`: what ran in the terminal when it began to end.
    ShuttingDown(Programs),
    /// Core to client, after `ShuttingDown`: the terminal's end is over, and whether its output
    /// was read to the end before it. False also when the end could not be carried out. The
    /// core then closes the connection and exits. A client that does not know it ignores it.
    Finished { output_read_to_end: bool },
    /// Core to a client attached to the terminal, once the terminal ended and the core let go
    /// of its clients: every byte of the output it had for this client was sent before this.
    /// The client closes the connection; the core exits only once each attached client did,
    /// so it knows the last output reached them (round 17 of the PR #64 review, finding 197).
    Ended,
    /// Core to client: a request failed, or something went wrong with the shell that the core
    /// cannot repair: the terminal's output can no longer be read, or whether the shell ended
    /// cannot be found out. A client that attaches later gets the latter right after `Live`.
    Error { message: String },
    #[serde(other)]
    Unknown,
}

pub struct FrameCodec {
    inner: LengthDelimitedCodec,
}

impl FrameCodec {
    pub fn new() -> Self {
        Self {
            inner: LengthDelimitedCodec::builder()
                .max_frame_length(MAX_FRAME_LEN)
                .new_codec(),
        }
    }
}

impl Default for FrameCodec {
    fn default() -> Self {
        Self::new()
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

impl Decoder for FrameCodec {
    type Item = Frame;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> io::Result<Option<Frame>> {
        let Some(mut body) = self.inner.decode(src)? else {
            return Ok(None);
        };
        if body.is_empty() {
            return Err(invalid("empty frame"));
        }
        let payload = body.split_off(1).freeze();
        Ok(Some(match body[0] {
            KIND_CONTROL => Frame::Control(
                serde_json::from_slice(&payload)
                    .map_err(|e| invalid(format!("bad control message: {e}")))?,
            ),
            KIND_INPUT => Frame::Input(payload),
            KIND_OUTPUT => Frame::Output(payload),
            other => Frame::Unknown(other),
        }))
    }
}

impl Encoder<Frame> for FrameCodec {
    type Error = io::Error;

    fn encode(&mut self, frame: Frame, dst: &mut BytesMut) -> io::Result<()> {
        let mut body = BytesMut::new();
        match frame {
            Frame::Control(control) => {
                body.put_u8(KIND_CONTROL);
                body.extend_from_slice(&serde_json::to_vec(&control)?);
            }
            Frame::Input(bytes) => {
                body.put_u8(KIND_INPUT);
                body.extend_from_slice(&bytes);
            }
            Frame::Output(bytes) => {
                body.put_u8(KIND_OUTPUT);
                body.extend_from_slice(&bytes);
            }
            Frame::Unknown(kind) => return Err(invalid(format!("cannot send frame kind {kind}"))),
        }
        self.inner.encode(body.freeze(), dst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(frame: Frame) -> Frame {
        let mut codec = FrameCodec::new();
        let mut buf = BytesMut::new();
        codec.encode(frame, &mut buf).unwrap();
        let decoded = codec.decode(&mut buf).unwrap().unwrap();
        assert!(buf.is_empty());
        decoded
    }

    #[test]
    fn every_frame_kind_survives_a_roundtrip() {
        let frames = [
            Frame::Control(Control::Hello {
                protocol: PROTOCOL_VERSION,
                client: "test".into(),
            }),
            Frame::Control(Control::Programs(Programs {
                known: true,
                programs: vec![ProgramInfo {
                    pid: 7,
                    name: "ping".into(),
                    start_time: 1,
                }],
            })),
            Frame::Control(Control::ShellExited { code: None }),
            Frame::Control(Control::Shutdown),
            Frame::Control(Control::ShuttingDown(Programs {
                known: false,
                programs: vec![],
            })),
            Frame::Control(Control::Finished {
                output_read_to_end: false,
            }),
            Frame::Control(Control::ShellStarted),
            Frame::Control(Control::RestartFailed {
                message: "no shell".into(),
            }),
            Frame::Control(Control::Attach {}),
            Frame::Control(Control::Attached { cols: 80, rows: 24 }),
            Frame::Control(Control::Resized {
                cols: 120,
                rows: 40,
            }),
            Frame::Control(Control::Live),
            Frame::Input(Bytes::from_static("한글 입력\r".as_bytes())),
            Frame::Output(Bytes::from_static(b"\x1b[31mred\x1b[m")),
        ];
        for frame in frames {
            assert_eq!(roundtrip(frame.clone()), frame);
        }
    }

    #[test]
    fn unknown_control_type_and_extra_fields_are_ignored() {
        let mut codec = FrameCodec::new();
        let mut buf = BytesMut::new();
        for json in [
            br#"{"type":"something_new","x":1}"#.as_slice(),
            br#"{"type":"attach","cols":80,"rows":24,"later":"field"}"#.as_slice(),
        ] {
            let mut body = BytesMut::new();
            body.put_u8(KIND_CONTROL);
            body.extend_from_slice(json);
            LengthDelimitedCodec::new()
                .encode(body.freeze(), &mut buf)
                .unwrap();
        }
        assert_eq!(
            codec.decode(&mut buf).unwrap(),
            Some(Frame::Control(Control::Unknown))
        );
        assert_eq!(
            codec.decode(&mut buf).unwrap(),
            Some(Frame::Control(Control::Attach {}))
        );
    }

    #[test]
    fn a_shutdown_is_its_type_alone() {
        let mut codec = FrameCodec::new();
        let mut buf = BytesMut::new();
        codec
            .encode(Frame::Control(Control::Shutdown), &mut buf)
            .unwrap();
        let mut expected = vec![KIND_CONTROL];
        expected.extend_from_slice(br#"{"type":"shutdown"}"#);
        assert_eq!(&buf[4..], expected.as_slice());
    }

    #[test]
    fn unknown_frame_kind_is_reported_not_fatal() {
        let mut codec = FrameCodec::new();
        let mut buf = BytesMut::new();
        LengthDelimitedCodec::new()
            .encode(Bytes::from_static(&[9, 1, 2]), &mut buf)
            .unwrap();
        assert_eq!(codec.decode(&mut buf).unwrap(), Some(Frame::Unknown(9)));
    }

    #[test]
    fn bad_json_and_empty_frames_are_errors() {
        let mut codec = FrameCodec::new();
        let mut buf = BytesMut::new();
        LengthDelimitedCodec::new()
            .encode(Bytes::from_static(&[KIND_CONTROL, b'{']), &mut buf)
            .unwrap();
        assert!(codec.decode(&mut buf).is_err());

        let mut buf = BytesMut::new();
        LengthDelimitedCodec::new()
            .encode(Bytes::new(), &mut buf)
            .unwrap();
        assert!(codec.decode(&mut buf).is_err());
    }
}
