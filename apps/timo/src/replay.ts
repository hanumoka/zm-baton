/**
 * The steps of reading the core's record of the output into a terminal (core/src/restore.rs).
 * Each step runs in the callback of a write, so it happens after the bytes written before it
 * and before the bytes written after it.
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

/** `resized`: the terminal had this size from here on. */
export function resizeInRecord(term: Writable, cols: number, rows: number): void {
  term.write(NOTHING, () => term.resize(cols, rows));
}

/** `live`: runs `done` once everything before it has been read. */
export function endRecord(term: Writable, done: () => void): void {
  term.write(NOTHING, done);
}
