import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Composed } from './composed';

/** xterm.js's input box, the text it sent, and the text `Composed` sent. */
function setUp() {
  const box = { value: '' };
  const shell: string[] = [];
  const composed = new Composed(box, (text) => shell.push(text));
  /** As xterm.js does once its task runs: sends the box's text from `from`, if any. */
  const xtermSends = (from: number, to = box.value.length) => {
    const text = box.value.slice(from, to);
    if (text.length > 0) {
      composed.sent(text);
      shell.push(text);
    }
  };
  /** As xterm.js does as the box loses the keyboard. */
  const blur = () => {
    composed.emptying();
    box.value = '';
  };
  /** As xterm.js does with text pasted: sends it, then empties the box. */
  const paste = (text: string) => {
    composed.emptying();
    composed.sent(text);
    shell.push(text);
    box.value = '';
  };
  return { box, shell, composed, xtermSends, blur, paste };
}

describe('a syllable the input method gave up (round 24, findings 260 and 261)', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it('reaches the shell once when the keyboard leaves before xterm.js sent it', () => {
    const { box, shell, composed, xtermSends, blur } = setUp();
    composed.start();
    box.value = '한';
    composed.end();
    blur();
    // xterm.js's task then finds the box empty.
    xtermSends(0);
    vi.runAllTimers();
    expect(shell).toEqual(['한']);
  });

  it('is not sent again once xterm.js sent it', () => {
    const { box, shell, composed, xtermSends, blur } = setUp();
    composed.start();
    box.value = '한';
    composed.end();
    xtermSends(0);
    blur();
    vi.runAllTimers();
    expect(shell).toEqual(['한']);
    // Nor once its task is over, whatever it sent.
    composed.start();
    box.value = '글';
    composed.end();
    vi.runAllTimers();
    composed.emptying();
    expect(shell).toEqual(['한']);
  });

  it('comes with the next one given up as the keyboard leaves, in order, each once', () => {
    const { box, shell, composed, xtermSends, blur } = setUp();
    composed.start();
    box.value = '한';
    composed.end();
    composed.start();
    box.value = '한글';
    // The keyboard leaves while 글 is composed: the browser gives it up first.
    composed.end();
    blur();
    xtermSends(0);
    xtermSends(1);
    vi.runAllTimers();
    expect(shell).toEqual(['한글']);
  });

  it('sends only what xterm.js did not, when it sent the first and the keyboard left in the second', () => {
    const { box, shell, composed, xtermSends, blur } = setUp();
    composed.start();
    box.value = '한';
    composed.end();
    composed.start();
    box.value = '한글';
    // xterm.js's task for 한 runs while 글 is composed: it sends up to where 글 began.
    xtermSends(0, 1);
    composed.end();
    blur();
    vi.runAllTimers();
    expect(shell).toEqual(['한', '글']);
  });

  it('comes before text pasted right after it, also the same text (round 25, finding 270)', () => {
    const { box, shell, composed, xtermSends, paste } = setUp();
    composed.start();
    box.value = '한';
    composed.end();
    paste('한');
    xtermSends(0);
    vi.runAllTimers();
    composed.start();
    box.value = '글';
    composed.end();
    paste('추가');
    xtermSends(0);
    vi.runAllTimers();
    expect(shell).toEqual(['한', '한', '글', '추가']);
  });

  it('holds a right click back until xterm.js read the syllable (round 26, finding 281)', () => {
    const { box, shell, composed, xtermSends } = setUp();
    /** As xterm.js does with a right click: puts the output selected in the box. */
    const rightClick = () => {
      box.value = 'ABCD';
    };
    /** The input method gives the syllable up: xterm.js's listener asks for its task first. */
    const end = () => {
      setTimeout(() => xtermSends(0), 0);
      composed.end();
    };
    // A click while the syllable is composed.
    composed.start();
    box.value = '한';
    expect(composed.afterRead(rightClick)).toBe(true);
    end();
    vi.runAllTimers();
    expect(shell).toEqual(['한']);
    expect(box.value).toBe('ABCD');
    // A click after it was given up, before xterm.js read it.
    box.value = '';
    composed.start();
    box.value = '글';
    end();
    expect(composed.afterRead(rightClick)).toBe(true);
    vi.runAllTimers();
    expect(shell).toEqual(['한', '글']);
    // With nothing to read, a click goes at once.
    const clicked = vi.fn();
    expect(composed.afterRead(clicked)).toBe(false);
    expect(clicked).toHaveBeenCalledOnce();
  });

  it('holds a right click back after a key the input method has (round 27, finding 292)', () => {
    const { box, shell, composed } = setUp();
    /** As xterm.js does with a key of code 229 and no syllable composed: in a task, sends what
     *  the box got since the key. */
    const key = () => {
      const before = box.value;
      setTimeout(() => {
        const added = box.value.replace(before, '');
        if (added.length > 0) shell.push(added);
      }, 0);
      composed.keyed();
    };
    const rightClick = () => {
      box.value = 'ABCD';
    };
    key();
    expect(composed.busy).toBe(true);
    expect(composed.afterRead(rightClick)).toBe(true);
    vi.runAllTimers();
    expect(shell).toEqual([]);
    expect(box.value).toBe('ABCD');
    expect(composed.busy).toBe(false);
  });

  it('sends nothing while nothing was given up', () => {
    const { box, shell, composed, blur } = setUp();
    box.value = 'abc';
    composed.sent('\x1b[O');
    blur();
    expect(shell).toEqual([]);
  });
});
