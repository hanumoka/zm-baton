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
const none = () => {};

/**
 * Writes `data`, then runs `then` once xterm.js read it. If xterm.js refuses the write (it
 * throws once more than 50,000,000 bytes wait in its queue), runs `refused`, then `then` at
 * once: the steps of the connection go on, its end too (round 19 of the PR #64 review, finding
 * 219: the end of the connection threw, and no warning came), and the window says that its
 * screen does not show all it got (round 20, finding 226). The window hands xterm.js no more
 * than 1 MiB and one piece of output unparsed (`AHEAD` in terminal.ts), so its own writes do
 * not get there; a step that runs early then is backlog item H-151.
 */
function written(term: Writable, data: Uint8Array, then: () => void, refused: () => void): void {
  try {
    term.write(data, then);
  } catch {
    refused();
    then();
  }
}

/**
 * `attached`: reset, and take the size the record began with, if `current()` still says the
 * connection that sent it is the window's.
 */
export function startRecord(
  term: Writable,
  cols: number,
  rows: number,
  current: () => boolean,
  refused: () => void = none,
): void {
  written(
    term,
    RESET,
    () => {
      if (current()) term.resize(cols, rows);
    },
    refused,
  );
}

/**
 * `resized`, in the record or live: the terminal has this size from here on, if `current()`
 * still says the connection that sent it is the window's. The window changes its size only
 * here, when the core says so, never when it asks the core. A size from a connection that
 * ended before xterm.js got here is not applied: the next connection's record sets its own.
 */
export function resizeAt(
  term: Writable,
  cols: number,
  rows: number,
  current: () => boolean,
  refused: () => void = none,
): void {
  written(
    term,
    NOTHING,
    () => {
      if (current()) term.resize(cols, rows);
    },
    refused,
  );
}

/**
 * `live`: runs `done` once everything before it has been read, if `current()` still says the
 * connection that sent it is the window's. A connection that ended before xterm.js got here
 * must not make the next one live.
 */
export function endRecord(
  term: Writable,
  current: () => boolean,
  done: () => void,
  refused: () => void = none,
): void {
  whenRead(term, current, done, refused);
}

/**
 * Runs `done` once xterm.js read everything written before, if `current()` still says the
 * connection is the window's. The end of a connection waits for it, so what the connection
 * wrote before, a size change too, takes place first (round 18 of the PR #64 review, finding
 * 208).
 */
export function whenRead(
  term: Writable,
  current: () => boolean,
  done: () => void,
  refused: () => void = none,
): void {
  written(
    term,
    NOTHING,
    () => {
      if (current()) done();
    },
    refused,
  );
}
