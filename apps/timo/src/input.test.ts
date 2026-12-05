import { describe, expect, it } from 'vitest';

import { binaryBytes, coreAnswers, inputAction, textBytes } from './input';

describe('inputAction', () => {
  it('sends every key while the shell runs', () => {
    expect(inputAction('running', 'a')).toBe('send');
    expect(inputAction('running', '\r')).toBe('send');
  });

  it('starts a new shell on Enter after the shell ended, and ignores other keys', () => {
    expect(inputAction('ended', '\r')).toBe('restart');
    expect(inputAction('ended', 'a')).toBe('ignore');
  });

  it('ignores every key while a new shell is being started', () => {
    expect(inputAction('starting', '\r')).toBe('ignore');
    expect(inputAction('starting', 'a')).toBe('ignore');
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

describe('coreAnswers', () => {
  it('leaves to the core the four queries it answers', () => {
    expect(coreAnswers('', 'n', [6])).toBe(true);
    expect(coreAnswers('', 'n', [5])).toBe(true);
    expect(coreAnswers('', 'c', [0])).toBe(true);
    expect(coreAnswers('', 'c', [])).toBe(true);
    expect(coreAnswers('>', 'c', [0])).toBe(true);
    expect(coreAnswers('', 'n', [[6, 1]])).toBe(true);
  });

  it('leaves the rest to xterm.js', () => {
    expect(coreAnswers('', 'n', [7])).toBe(false);
    expect(coreAnswers('?', 'n', [6])).toBe(false);
    expect(coreAnswers('', 'c', [1])).toBe(false);
    expect(coreAnswers('=', 'c', [0])).toBe(false);
  });
});
