/** What a key press does: go to the shell, start a new shell, or nothing. */
export type InputAction = 'send' | 'restart' | 'ignore';

/**
 * After the shell has ended the terminal waits for Enter to start a new one; other keys do
 * nothing. Otherwise every key goes to the shell.
 */
export function inputAction(shellEnded: boolean, data: string): InputAction {
  if (!shellEnded) return 'send';
  return data === '\r' ? 'restart' : 'ignore';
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
