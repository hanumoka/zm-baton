import { Terminal } from '@xterm/xterm';
import { describe, expect, it } from 'vitest';

import { endRecord, resizeAt, startRecord } from './replay';

/**
 * A window that attaches and reads the core's record must end up where a window that stayed
 * attached is, in xterm.js itself: the record is the output and the size changes, in order
 * (core/src/restore.rs). The session below uses what the core's screen parser (vt100) reads
 * differently from xterm.js: 1047, scroll regions, a title split inside a character.
 */

type Step = { output: Uint8Array } | { cols: number; rows: number };

const encoder = new TextEncoder();

function out(...parts: (string | number[])[]): Step {
  const chunks = parts.map((part) => (typeof part === 'string' ? encoder.encode(part) : Uint8Array.from(part)));
  const output = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
  let at = 0;
  for (const chunk of chunks) {
    output.set(chunk, at);
    at += chunk.length;
  }
  return { output };
}

const SESSION: Step[] = [
  out('한글 prompt> '),
  out('\x1b[31mred\x1b[m\r\n', 'line\r\n'.repeat(8)),
  // A title that ends inside 한 (ED 95 9C), finished by the next read.
  out([0x1b, 0x5d, 0x30, 0x3b, 0xed, 0x95]),
  out([0x9c], ' title\x07after'),
  { cols: 24, rows: 6 },
  out('\x1b[?1047hALT\x1b[2;4r\x1b[4;1Ha\r\nb\r\nc\r\nd'),
  out('\x1b[?2004h\x1b[?1h'),
  out('\x1b[r\x1b[?1047l'),
  { cols: 12, rows: 4 },
  out('region \x1b[2;3r\x1b[3;1H1\r\n2\r\n3\r\n4\x1b[r\x1b[1;2H\x1b[K'),
  // C1 controls as the core rewrites them (core/src/stream.rs).
  out('\x18\x1b[1m', 'bold\x18\x1b[m\x18'),
  out('\x1b[?1049h\x1b[Hfull screen'),
  { cols: 30, rows: 8 },
  out('\x1b[?1049lend\r\n'),
];

const START = { cols: 20, rows: 5 };

function terminal(cols: number, rows: number): Terminal {
  return new Terminal({ cols, rows, scrollback: 2000, allowProposedApi: true });
}

function write(term: Terminal, data: Uint8Array): Promise<void> {
  return new Promise((done) => term.write(data, done));
}

async function apply(term: Terminal, steps: Step[]): Promise<void> {
  for (const step of steps) {
    if ('output' in step) await write(term, step.output);
    else term.resize(step.cols, step.rows);
  }
}

/**
 * What a person could see or a program could ask: the normal buffer always, the alternate one
 * while it is active (xterm.js clears it when it is left), each line's cells (characters,
 * width, colours, bold) and wrapping, the cursor, and the modes xterm.js reports.
 */
function snapshot(term: Terminal) {
  const buffer = (which: 'normal' | 'alternate') => {
    const b = term.buffer[which];
    const lines = [];
    for (let y = 0; y < b.length; y++) {
      const line = b.getLine(y);
      if (!line) continue;
      const cells = [];
      for (let x = 0; x < term.cols; x++) {
        const cell = line.getCell(x);
        if (!cell) continue;
        cells.push([cell.getChars(), cell.getWidth(), cell.getFgColor(), cell.getBgColor(), cell.isBold()]);
      }
      lines.push({ wrapped: line.isWrapped, cells });
    }
    return { lines, cursor: [b.cursorX, b.cursorY], baseY: b.baseY };
  };
  return {
    size: [term.cols, term.rows],
    active: term.buffer.active.type,
    normal: buffer('normal'),
    alternate: term.buffer.active.type === 'alternate' ? buffer('alternate') : null,
    modes: { ...term.modes },
  };
}

async function replayed(steps: Step[]): Promise<Terminal> {
  // A terminal that showed something else, at another size, and stopped inside a title.
  const term = terminal(50, 10);
  await write(term, encoder.encode('old screen\r\n\x1b[?1049h\x1b]0;half'));
  startRecord(term, START.cols, START.rows, () => true);
  for (const step of steps) {
    if ('output' in step) term.write(step.output);
    else resizeAt(term, step.cols, step.rows, () => true);
  }
  await new Promise<void>((done) =>
    endRecord(
      term,
      () => true,
      () => done(),
    ),
  );
  return term;
}

describe('the record of the output', () => {
  it('puts a window that attaches where a window that stayed attached is, at every step', async () => {
    const live = terminal(START.cols, START.rows);
    const seen = [snapshot(live)];
    for (const step of SESSION) {
      await apply(live, [step]);
      seen.push(snapshot(live));
    }
    for (let k = 0; k <= SESSION.length; k++) {
      const term = await replayed(SESSION.slice(0, k));
      expect(snapshot(term), `after the record of ${k} steps`).toEqual(seen[k]);
      await apply(term, SESSION.slice(k));
      expect(snapshot(term), `after the rest, record of ${k} steps`).toEqual(seen[SESSION.length]);
      term.dispose();
    }
    live.dispose();
  });

  it('starts from a reset terminal even when the old one stopped inside a sequence', async () => {
    const term = await replayed([out('fresh')]);
    expect(term.buffer.active.type).toBe('normal');
    expect(term.buffer.active.getLine(0)?.translateToString(true)).toBe('fresh');
    expect([term.cols, term.rows]).toEqual([START.cols, START.rows]);
    term.dispose();
  });

  it('changes the size after the output that came before it, read or not', async () => {
    // The core sends output written at 20 columns on the alternate screen, then `resized`
    // to 8. A window that has not read the output yet still reads it at 20 columns.
    const output = encoder.encode('\x1b[?1049h\x1b[H\x1b[2J' + 'x'.repeat(5000) + '\x1b[1;12HX');
    const late = terminal(20, 5);
    late.write(output);
    resizeAt(late, 8, 5, () => true);
    await write(late, new Uint8Array());

    const inOrder = terminal(20, 5);
    await write(inOrder, output);
    inOrder.resize(8, 5);
    expect(snapshot(late)).toEqual(snapshot(inOrder));
    late.dispose();
    inOrder.dispose();
  });

  it('leaves the next connection alone when the one that sent `live` has ended', async () => {
    const term = terminal(20, 5);
    let connection = 1;
    let live = false;
    // A large record is still being read when `live` comes, and the connection then ends.
    term.write(encoder.encode('line\r\n'.repeat(20000)));
    const sentBy = connection;
    endRecord(
      term,
      () => sentBy === connection,
      () => {
        live = true;
      },
    );
    connection = 2;
    await write(term, new Uint8Array());
    expect(live).toBe(false);

    // The current connection's `live` still counts.
    endRecord(
      term,
      () => connection === 2,
      () => {
        live = true;
      },
    );
    await write(term, new Uint8Array());
    expect(live).toBe(true);
    term.dispose();
  });

  it('applies a size only for the connection that sent it', async () => {
    const term = terminal(20, 5);
    let connection = 1;
    // A size comes while output is still being read, and the connection then ends.
    term.write(encoder.encode('line\r\n'.repeat(20000)));
    const sentBy = connection;
    resizeAt(term, 9, 5, () => sentBy === connection);
    startRecord(term, 11, 5, () => sentBy === connection);
    connection = 2;
    await write(term, new Uint8Array());
    expect([term.cols, term.rows]).toEqual([20, 5]);

    // The next connection's sizes apply.
    startRecord(term, 25, 6, () => connection === 2);
    resizeAt(term, 30, 7, () => connection === 2);
    await write(term, new Uint8Array());
    expect([term.cols, term.rows]).toEqual([30, 7]);
    term.dispose();
  });
});
