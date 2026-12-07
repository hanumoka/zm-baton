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
  | { type: 'restart_failed'; message: string }
  | { type: 'disconnected' }
  | { type: 'core_error'; message: string }
  | { type: 'refused'; message: string }
  | { type: 'let_go'; message: string }
  | { type: 'ended'; message: string };

export type Message = { kind: 'output'; bytes: Uint8Array } | { kind: 'event'; event: CoreEvent };

/**
 * What the window says when its connection to the core closed. If the core had said why it did
 * not attach this window or why the connection closes (`refused`), that stays at the start
 * (round 14 of the PR #64 review, finding 172), and the notice that said it goes from the list
 * under the terminal; so does the notice that the screen missed output.
 */
export function disconnectedText(refused: string | null, dropped = false): string {
  const closed = '티모 코어와 연결이 끊겼습니다. 코어가 끝났을 수 있습니다.';
  const said = refused === null ? closed : `${refused}\n그 뒤 ${closed}`;
  return dropped ? `${said}\n${DROPPED}` : said;
}

/**
 * Said when xterm.js refused output of the connection (round 18 of the PR #64 review,
 * finding 209): the window got it, and its screen does not show it.
 */
export const DROPPED = '이 창의 화면은 받은 출력의 일부를 그리지 못했습니다.';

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
