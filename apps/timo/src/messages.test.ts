import { Terminal } from '@xterm/xterm';
import { describe, expect, it } from 'vitest';

import {
  CANCEL,
  coreNotice,
  disconnectedText,
  notice,
  PLAIN,
  READABLE,
  readMessage,
} from './messages';

const encoder = new TextEncoder();

describe('readMessage', () => {
  it('reads a refusal as an event of its own', () => {
    const body = encoder.encode(JSON.stringify({ type: 'refused', message: '끝내는 중' }));
    const message = new Uint8Array([1, ...body]);
    expect(readMessage(message)).toEqual({
      kind: 'event',
      event: { type: 'refused', message: '끝내는 중' },
    });
  });
});

describe('disconnectedText', () => {
  it('says only that the connection closed when the core gave no reason', () => {
    expect(disconnectedText(null)).toBe('티모 코어와 연결이 끊겼습니다. 코어가 끝났을 수 있습니다.');
  });

  it('keeps why the core did not attach the window, before the closed connection', () => {
    const why = '이 터미널을 끝내는 중이라 다시 붙지 않았습니다.';
    const text = disconnectedText(why);
    expect(text).toBe(`${why}\n\n그 뒤 티모 코어와 연결이 끊겼습니다. 코어가 끝났을 수 있습니다.`);
  });
});

function write(term: Terminal, data: string): Promise<void> {
  return new Promise((done) => term.write(data, () => done()));
}

describe('notice', () => {
  it('starts and ends a line of its own, wherever the cursor was', () => {
    expect(coreNotice('끝내는 중')).toBe(
      `${CANCEL}${PLAIN}${READABLE}\r\n[티모 코어: 끝내는 중]\r\n`,
    );
  });

  it('is readable whatever attributes the program left (round 16, finding 194)', async () => {
    const term = new Terminal({ cols: 40, rows: 6, allowProposedApi: true });
    // Hidden text, blue on blue, from column 0 to 7, then an unfinished title.
    await write(term, '\x1b[8;34;44mhidden!\x1b]0;unfinished');
    await write(term, notice('알림'));
    const buffer = term.buffer.active;
    const line = buffer.getLine(1)!;
    expect(line.translateToString(true)).toBe('[알림]');
    for (let x = 0; x < 6; x++) {
      const cell = line.getCell(x)!;
      expect(cell.isInvisible()).toBe(0);
      expect(cell.isFgDefault() && cell.isBgDefault()).toBe(true);
    }
    expect([buffer.cursorX, buffer.cursorY]).toEqual([0, 2]);
  });

  it('is readable in the line-drawing set and with wrapping off (round 17, finding 203)', async () => {
    const term = new Terminal({ cols: 8, rows: 6, allowProposedApi: true });
    // The line-drawing set in G0, then G1 in use, and wrapping off.
    await write(term, '\x1b(0\x0e\x1b[?7lqqq');
    await write(term, notice('Enter ok'));
    const buffer = term.buffer.active;
    const lines = [1, 2].map((y) => buffer.getLine(y)!.translateToString(true));
    expect(lines.join('')).toBe('[Enter ok]');
  });

  it('is readable in a scroll region of two lines, in origin mode (round 18, finding 212)', async () => {
    const term = new Terminal({ cols: 8, rows: 6, allowProposedApi: true });
    await write(term, '\x1b[?6h\x1b[2;3rab');
    await write(term, notice('Enter ok'));
    const buffer = term.buffer.active;
    const shown = [0, 1, 2, 3, 4, 5].map((y) => buffer.getLine(y)!.translateToString(true));
    expect(shown.join('')).toContain('[Enter ok]');
  });

  it("keeps the program's last line in the scroll region it left (round 19, finding 217)", async () => {
    const term = new Terminal({ cols: 20, rows: 6, allowProposedApi: true });
    // Lines 3 and 4 scroll; the last output on line 3, the cursor on line 4.
    await write(term, '\x1b[3;4r\x1b[3;1HLAST-217\x1b[4;1H');
    await write(term, notice('Enter ok'));
    const buffer = term.buffer.active;
    const all = [];
    for (let y = 0; y < buffer.length; y++) all.push(buffer.getLine(y)!.translateToString(true));
    expect(all).toContain('LAST-217');
    expect(all.join('')).toContain('[Enter ok]');
  });
});
