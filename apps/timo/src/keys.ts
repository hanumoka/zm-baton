/**
 * Keys the window takes before the terminal (round 22 of the PR #64 review, finding 244). The
 * terminal takes every other key, Tab too, so these are the way to the parts of the window the
 * keyboard reached no other way:
 * - Ctrl+Shift+N goes to Timo's notices under the terminal, where Tab, the arrows and Page
 *   Up/Down work as on a page; Escape there goes back to the terminal;
 * - Ctrl+Shift with the arrows, Page Up/Down, Home or End moves a terminal larger than the
 *   window, the way Windows Terminal scrolls with them; Home goes to the top left, End to the
 *   bottom left, where a prompt starts. Taken only while the terminal is larger
 *   in that direction: otherwise they go to the shell, where PowerShell selects words with
 *   Ctrl+Shift and the arrows. While it is larger they stay the window's, also at the edge it
 *   cannot go past: a key held to scroll would otherwise go on into the program once the edge
 *   is reached (round 23 of the PR #64 review, finding 253). To give them to the program, make
 *   the window large enough for the terminal.
 */

export type Move = 'up' | 'down' | 'left' | 'right' | 'page-up' | 'page-down' | 'top' | 'bottom';

type Pressed = Pick<KeyboardEvent, 'ctrlKey' | 'shiftKey' | 'altKey' | 'metaKey' | 'code'>;

/** Whether the input method has the key: it is composing a syllable, as the Korean one does.
 *  Browsers name such a key 229 also on the key that starts a syllable. */
export function composing(key: Pick<KeyboardEvent, 'isComposing' | 'keyCode'>): boolean {
  return key.isComposing || key.keyCode === 229;
}

const MOVES: Record<string, Move> = {
  ArrowUp: 'up',
  ArrowDown: 'down',
  ArrowLeft: 'left',
  ArrowRight: 'right',
  PageUp: 'page-up',
  PageDown: 'page-down',
  Home: 'top',
  End: 'bottom',
};

/** What a key does in the window, or null for a key of the terminal. By the key's place
 *  (`code`), so the Korean input mode does not change it. */
export function windowKey(key: Pressed): Move | 'notices' | null {
  if (!key.ctrlKey || !key.shiftKey || key.altKey || key.metaKey) return null;
  if (key.code === 'KeyN') return 'notices';
  return MOVES[key.code] ?? null;
}

type Box = Pick<
  HTMLElement,
  'scrollLeft' | 'scrollTop' | 'scrollWidth' | 'scrollHeight' | 'clientWidth' | 'clientHeight'
>;

/** How far a move goes at once, in CSS pixels: about three lines of the terminal. */
export const STEP = 48;

/**
 * Where `move` scrolls `box`, as [left, top], or null if the box is not larger than its view in
 * that direction: the key then goes to the terminal.
 */
export function moved(move: Move, box: Box): [number, number] | null {
  const across = box.scrollWidth > box.clientWidth;
  const down = box.scrollHeight > box.clientHeight;
  const { scrollLeft: left, scrollTop: top } = box;
  const page = Math.max(STEP, box.clientHeight - STEP);
  switch (move) {
    case 'left':
      return across ? [left - STEP, top] : null;
    case 'right':
      return across ? [left + STEP, top] : null;
    case 'up':
      return down ? [left, top - STEP] : null;
    case 'down':
      return down ? [left, top + STEP] : null;
    case 'page-up':
      return down ? [left, top - page] : null;
    case 'page-down':
      return down ? [left, top + page] : null;
    case 'top':
      return across || down ? [0, 0] : null;
    case 'bottom':
      return across || down ? [0, box.scrollHeight] : null;
  }
}
