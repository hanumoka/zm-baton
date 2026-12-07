/**
 * Messages from the window's Rust side (src-tauri/src/commands.rs): one channel carries the
 * output and the events in the order the core sent them. Each message is a kind byte, then
 * the output bytes (0) or an event as JSON (1).
 */

/** Events from src-tauri/src/commands.rs `TermEvent`. */
export type CoreEvent =
  | { type: 'attached'; cols: number; rows: number }
  | { type: 'resized'; cols: number; rows: number }
  | { type: 'live' }
  | { type: 'shell_exited'; code: number | null }
  | { type: 'shell_started' }
  | { type: 'disconnected' }
  | { type: 'core_error'; message: string }
  | { type: 'refused'; message: string }
  | { type: 'let_go'; message: string }
  | { type: 'ended'; message: string };

export type Message = { kind: 'output'; bytes: Uint8Array } | { kind: 'event'; event: CoreEvent };

/**
 * What the window says when its connection to the core closed. If the core had said why it did
 * not attach this window (`refused`), that stays at the start: the warning covers the terminal
 * where it was written (round 14 of the PR #64 review, finding 172).
 */
export function disconnectedText(refused: string | null, dropped = false): string {
  const closed = '티모 코어와 연결이 끊겼습니다. 코어가 끝났을 수 있습니다.';
  const said = refused === null ? closed : `${refused}\n\n그 뒤 ${closed}`;
  return dropped ? `${said}\n\n${DROPPED}` : said;
}

/**
 * Said when xterm.js refused output of the connection (round 18 of the PR #64 review,
 * finding 209): the window got it, and its screen does not show it.
 */
export const DROPPED = '이 창의 화면은 받은 출력의 일부를 그리지 못했습니다.';

/**
 * CAN, before a notice of the window's own: ends any sequence the shell left unfinished (a
 * title, say), so the notice is shown and not taken into it.
 */
export const CANCEL = '\x18';

/**
 * SGR 0, before a notice: it is shown with the default attributes, also after a program hid
 * its text (SGR 8) or left colours that make it unreadable (round 16 of the PR #64 review,
 * finding 194). xterm.js 6.0.0 cannot keep the program's attributes across it (it does not
 * read XTPUSHSGR and XTPOPSGR; measured), so what the program writes after a notice has the
 * default attributes until it sets its own. A notice comes in the middle of a program's
 * output only for a problem of the core.
 */
export const PLAIN = '\x1b[0m';

/**
 * Before a notice, after SGR 0:
 * 1. the whole screen as the scroll region, the cursor where it was (`ESC 7`, then `ESC [ r`,
 *    which moves the cursor to the top, then `ESC 8`). In a region of two or three lines the
 *    notice scrolled out of it as it was written (round 18 of the PR #64 review, finding 212);
 * 2. the ASCII character set in G0 and G0 in use (`ESC ( B`, SI), and line wrapping on
 *    (DECAWM). A program that left the line-drawing set turned the letters of a notice into
 *    other signs, and one that left wrapping off cut the notice at the edge (round 17,
 *    finding 203).
 *
 * Like the attributes, these stay as set here after the notice.
 */
export const READABLE = '\x1b7\x1b[r\x1b8\x1b(B\x0f\x1b[?7h';

/**
 * A notice of Timo's own, written in the terminal on a line of its own wherever the cursor
 * was (round 15 of the PR #64 review, finding 184), and readable whatever the program left.
 * The line feed that starts the line comes after `READABLE`: in the scroll region a program
 * left, it scrolled the program's last line out of the region, and it was lost (round 19,
 * finding 217).
 */
export function notice(text: string): string {
  return `${CANCEL}${PLAIN}${READABLE}\r\n[${text}]\r\n`;
}

/** A message of the core, a refusal too, as a notice. */
export function coreNotice(message: string): string {
  return notice(`티모 코어: ${message}`);
}

const OUTPUT = 0;
const EVENT = 1;
const decoder = new TextDecoder();

export function readMessage(message: Uint8Array): Message {
  const body = message.subarray(1);
  switch (message[0]) {
    case OUTPUT:
      return { kind: 'output', bytes: body };
    case EVENT:
      return { kind: 'event', event: JSON.parse(decoder.decode(body)) as CoreEvent };
    default:
      return {
        kind: 'event',
        event: { type: 'core_error', message: `알 수 없는 메시지 종류 ${message[0]}` },
      };
  }
}
