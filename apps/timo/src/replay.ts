/**
 * The steps of reading the core's output into a terminal (core/src/restore.rs). Each step
 * runs in the callback of a write, so it happens after the bytes written before it and before
 * the bytes written after it: the size changes at the same place in the output for a window
 * that reads the record and for one that stayed attached.
 */

/** The part of xterm.js `Terminal` these steps use. */
export interface Writable {
  write(data: Uint8Array, callback?: () => void): void;
  resize(cols: number, rows: number): void;
}

/** CAN, then RIS: drops any unfinished sequence and resets the terminal. */
const RESET = new Uint8Array([0x18, 0x1b, 0x63]);
const NOTHING = new Uint8Array(0);

/** `attached`: reset, and take the size the record began with. */
export function startRecord(term: Writable, cols: number, rows: number): void {
  term.write(RESET, () => term.resize(cols, rows));
}

/**
 * `resized`, in the record or live: the terminal has this size from here on. The window
 * changes its size only here, when the core says so, never when it asks the core.
 */
export function resizeAt(term: Writable, cols: number, rows: number): void {
  term.write(NOTHING, () => term.resize(cols, rows));
}

/**
 * `live`: runs `done` once everything before it has been read, if `current()` still says the
 * connection that sent it is the window's. A connection that ended before xterm.js got here
 * must not make the next one live.
 */
export function endRecord(term: Writable, current: () => boolean, done: () => void): void {
  term.write(NOTHING, () => {
    if (current()) done();
  });
}
