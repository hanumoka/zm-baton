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
  | { type: 'refused'; message: string };

export type Message = { kind: 'output'; bytes: Uint8Array } | { kind: 'event'; event: CoreEvent };

/**
 * What the window says when its connection to the core closed. If the core had said why it did
 * not attach this window (`refused`), that stays at the start: the warning covers the terminal
 * where it was written (round 14 of the PR #64 review, finding 172).
 */
export function disconnectedText(refused: string | null): string {
  const closed = '티모 코어와 연결이 끊겼습니다. 코어가 끝났을 수 있습니다.';
  return refused === null ? closed : `${refused}\n\n그 뒤 ${closed}`;
}

/**
 * CAN, before a notice of the window's own: ends any sequence the shell left unfinished (a
 * title, say), so the notice is shown and not taken into it.
 */
export const CANCEL = '\x18';

/**
 * A message of the core, written in the terminal on a line of its own: a refusal too, which
 * began where the cursor was (round 15 of the PR #64 review, finding 184).
 */
export function coreNotice(message: string): string {
  return `${CANCEL}\r\n[티모 코어: ${message}]\r\n`;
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
