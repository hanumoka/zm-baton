/** What a key press does: go to the shell, start a new shell, or nothing. */
export type InputAction = 'send' | 'restart' | 'ignore';

/** The shell as the window knows it: running, ended, or a new one asked for. */
export type ShellState = 'running' | 'ended' | 'starting';

/**
 * After the shell has ended the terminal waits for Enter to start a new one; other keys do
 * nothing. While a new shell is being started every key is ignored. Otherwise every key
 * goes to the shell.
 */
export function inputAction(shell: ShellState, data: string): InputAction {
  switch (shell) {
    case 'running':
      return 'send';
    case 'ended':
      return data === '\r' ? 'restart' : 'ignore';
    case 'starting':
      return 'ignore';
  }
}

const encoder = new TextEncoder();

/** Text from xterm.js `onData` as bytes for the core. */
export function textBytes(data: string): number[] {
  return Array.from(encoder.encode(data));
}

/** xterm.js `onBinary` gives one character per byte (some mouse reports). */
export function binaryBytes(data: string): number[] {
  return Array.from(data, (c) => c.charCodeAt(0) & 0xff);
}

/** CSI sequences, by prefix and final character, of which the core answers some. */
export const CORE_QUERIES = [
  { final: 'n' },
  { final: 'c' },
  { prefix: '>', final: 'c' },
] as const;

/**
 * Whether the core answers this query itself (core/src/replies.rs), so the window must not:
 * cursor position (`CSI 6 n`), status (`CSI 5 n`), and the primary and secondary device
 * attributes (`CSI c`, `CSI > c`). The first value of the first parameter decides, as in
 * the core; a missing one counts as 0.
 */
export function coreAnswers(prefix: string, final: string, params: (number | number[])[]): boolean {
  const first = params[0];
  const value = first === undefined ? 0 : typeof first === 'number' ? first : (first[0] ?? 0);
  if (prefix === '' && final === 'n') return value === 5 || value === 6;
  if ((prefix === '' || prefix === '>') && final === 'c') return value === 0;
  return false;
}
