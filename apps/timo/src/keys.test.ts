import { describe, expect, it } from 'vitest';

import { composing, moved, STEP, windowKey } from './keys';

const press = (code: string, keys: Partial<Record<'ctrlKey' | 'shiftKey' | 'altKey' | 'metaKey', boolean>> = {}) => ({
  ctrlKey: true,
  shiftKey: true,
  altKey: false,
  metaKey: false,
  code,
  ...keys,
});

/** A box 300 by 200 with this much to scroll, at this place. */
const box = (width: number, height: number, left = 0, top = 0) => ({
  scrollLeft: left,
  scrollTop: top,
  scrollWidth: width,
  scrollHeight: height,
  clientWidth: 300,
  clientHeight: 200,
});

describe('the keys of the window (round 22, finding 244)', () => {
  it('are Ctrl+Shift with N, the arrows, Page Up/Down, Home and End, in either input mode', () => {
    expect(windowKey(press('KeyN'))).toBe('notices');
    expect(windowKey(press('ArrowRight'))).toBe('right');
    expect(windowKey(press('PageDown'))).toBe('page-down');
    expect(windowKey(press('End'))).toBe('bottom');
    // Another modifier, or one missing: a key of the terminal.
    expect(windowKey(press('KeyN', { shiftKey: false }))).toBeNull();
    expect(windowKey(press('KeyN', { altKey: true }))).toBeNull();
    expect(windowKey(press('KeyC'))).toBeNull();
  });

  it('move a terminal larger than the window, and leave the keys to the shell otherwise', () => {
    expect(moved('right', box(900, 200))).toEqual([STEP, 0]);
    expect(moved('down', box(900, 200))).toBeNull();
    expect(moved('down', box(300, 600, 0, 10))).toEqual([0, 10 + STEP]);
    expect(moved('page-down', box(300, 600))).toEqual([0, 200 - STEP]);
    expect(moved('bottom', box(900, 600, 40, 0))).toEqual([0, 600]);
    expect(moved('top', box(900, 600, 40, 300))).toEqual([0, 0]);
    for (const move of ['left', 'right', 'up', 'down', 'page-up', 'page-down', 'top', 'bottom'] as const) {
      expect(moved(move, box(300, 200))).toBeNull();
    }
  });
});

describe('a key the input method has', () => {
  it('is told apart, also the one that starts a syllable (round 23, finding 251)', () => {
    expect(composing({ isComposing: true, keyCode: 78 })).toBe(true);
    expect(composing({ isComposing: false, keyCode: 229 })).toBe(true);
    expect(composing({ isComposing: false, keyCode: 78 })).toBe(false);
  });
});
