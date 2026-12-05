import { describe, expect, it } from 'vitest';

import { binaryBytes, inputAction, textBytes } from './input';

describe('inputAction', () => {
  it('sends every key while the shell runs', () => {
    expect(inputAction(false, 'a')).toBe('send');
    expect(inputAction(false, '\r')).toBe('send');
  });

  it('starts a new shell on Enter after the shell ended, and ignores other keys', () => {
    expect(inputAction(true, '\r')).toBe('restart');
    expect(inputAction(true, 'a')).toBe('ignore');
  });
});

describe('bytes for the core', () => {
  it('encodes Korean text as UTF-8', () => {
    expect(textBytes('한')).toEqual([0xed, 0x95, 0x9c]);
  });

  it('keeps binary characters as single bytes', () => {
    expect(binaryBytes('\x1b[M\xff')).toEqual([0x1b, 0x5b, 0x4d, 0xff]);
  });
});
