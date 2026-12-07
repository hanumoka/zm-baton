import { invoke } from '@tauri-apps/api/core';
import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import { describe, expect, it, vi } from 'vitest';

/**
 * The window's own handler (`TerminalView`) with real xterm.js; only Tauri's channel and
 * commands are stand-ins, and the terminal is not drawn.
 */
const tauri = vi.hoisted(() => ({ channels: [] as { onmessage: (message: ArrayBuffer) => void }[] }));
vi.mock('@tauri-apps/api/core', () => ({
  Channel: class {
    onmessage: (message: ArrayBuffer) => void = () => {};
    constructor() {
      tauri.channels.push(this);
    }
  },
  invoke: vi.fn(async () => undefined),
}));
vi.mock('@xterm/xterm/css/xterm.css', () => ({}));

import { TerminalView } from './terminal';

const encoder = new TextEncoder();

/** A message as src-tauri/src/commands.rs sends it: a kind byte, then the body. */
function message(kind: number, body: Uint8Array): ArrayBuffer {
  const bytes = new Uint8Array(body.length + 1);
  bytes[0] = kind;
  bytes.set(body, 1);
  return bytes.buffer;
}
const output = (data: string | Uint8Array) =>
  message(0, typeof data === 'string' ? encoder.encode(data) : data);
const event = (event: object) => message(1, encoder.encode(JSON.stringify(event)));

async function attached(term: Terminal) {
  const problems: (string | null)[] = [];
  const view = new TerminalView(null, { onProblem: (problem) => problems.push(problem) }, term);
  const before = tauri.channels.length;
  await view.attach();
  const channel = tauri.channels[before];
  return { view, problems, send: (data: ArrayBuffer) => channel.onmessage(data) };
}

function lines(term: Terminal): string[] {
  const buffer = term.buffer.active;
  const all = [];
  for (let y = 0; y < buffer.length; y++) all.push(buffer.getLine(y)!.translateToString(true));
  return all;
}

/** What the view keeps to itself, read and driven by the tests. */
type Inside = { live: boolean; fitToWindow(): void };
const inside = (view: TerminalView) => view as unknown as Inside;

/** The commands the page sent to the window process, by name. */
const sent = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name).length;

/** Waits until `seen` holds, as xterm.js parses in turns of its own. */
async function until(seen: () => boolean, ms = 30_000): Promise<void> {
  const start = Date.now();
  while (!seen()) {
    if (Date.now() - start > ms) throw new Error('not seen in time');
    await new Promise((done) => setTimeout(done, 20));
  }
}

describe('the end of a connection', () => {
  it('comes after what the connection wrote before it was read, its last size change too (round 18, finding 208)', async () => {
    const term = new Terminal({ cols: 20, rows: 5, allowProposedApi: true });
    const { problems, send } = await attached(term);
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    send(event({ type: 'live' }));
    send(event({ type: 'resized', cols: 8, rows: 5 }));
    send(output('12345678Z'));
    send(event({ type: 'ended', message: '끝' }));
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));

    expect(term.cols).toBe(8);
    const shown = lines(term);
    expect(shown.slice(0, 2)).toEqual(['12345678', 'Z']);
    expect(shown.join('')).toContain('끝');
  });
});

describe('a window that gets output faster than it draws', () => {
  it('draws all of it, the last bytes too, and says nothing was dropped (round 18, finding 209)', async () => {
    const term = new Terminal({ cols: 80, rows: 5, scrollback: 10, allowProposedApi: true });
    const { problems, send } = await attached(term);
    send(event({ type: 'attached', cols: 80, rows: 5 }));
    send(event({ type: 'live' }));
    // 60 MB at once, more than xterm.js keeps in its write queue (50,000,000).
    const chunk = encoder.encode(`${'x'.repeat(78)}\r\n`.repeat(12_500));
    for (let i = 0; i < 60; i++) send(output(chunk));
    send(output('timo-end-209\r\n'));
    send(event({ type: 'ended', message: '끝' }));
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));

    const shown = lines(term).join('\n');
    expect(shown).toContain('timo-end-209');
    expect(shown).not.toContain('그리지 못했습니다');
    expect(problems.at(-1)).not.toContain('그리지 못했습니다');
  }, 120_000);

  it('says so when xterm.js refuses output anyway', async () => {
    const term = new Terminal({ cols: 40, rows: 6, allowProposedApi: true });
    const write = term.write.bind(term);
    let refuse = false;
    term.write = ((data: string | Uint8Array, callback?: () => void) => {
      if (refuse && typeof data !== 'string') throw new Error('write data discarded');
      write(data, callback);
    }) as Terminal['write'];
    const { problems, send } = await attached(term);
    send(event({ type: 'attached', cols: 40, rows: 6 }));
    send(event({ type: 'live' }));
    refuse = true;
    send(output('lost'));
    refuse = false;
    send(event({ type: 'ended', message: '모두 받았습니다.' }));
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));

    expect(lines(term).join('')).toContain('그리지 못했습니다');
    expect(problems.at(-1)).toContain('그리지 못했습니다');
  });
});

describe('a connection that ended', () => {
  it("keeps the last screen at the record's size, the lines below the cursor too (round 19, finding 216)", async () => {
    const term = new Terminal({ cols: 80, rows: 30, allowProposedApi: true });
    // The window is 59 by 10: fitting it to the window gives the terminal fewer rows.
    const fit = vi.spyOn(FitAddon.prototype, 'fit').mockImplementation(() => term.resize(59, 10));
    try {
      const { view, problems, send } = await attached(term);
      send(event({ type: 'attached', cols: 80, rows: 30 }));
      // The last output on line 24, the cursor back on line 5.
      send(output('\x1b[24;1Htimo-mark-216\x1b[5;1H'));
      send(event({ type: 'live' }));
      send(event({ type: 'ended', message: '끝' }));
      send(event({ type: 'disconnected' }));
      await until(() => problems.some((problem) => problem !== null));
      // The window is resized, then attaching again fails.
      inside(view).fitToWindow();
      vi.mocked(invoke).mockRejectedValueOnce(new Error('no core'));
      await view.attach();

      expect([term.cols, term.rows]).toEqual([80, 30]);
      expect(lines(term)).toContain('timo-mark-216');
    } finally {
      fit.mockRestore();
    }
  });

  it('sends no keys and no sizes once it ended, while what came before is read (round 19, finding 220)', async () => {
    const term = new Terminal({ cols: 20, rows: 5, allowProposedApi: true });
    const { view, problems, send } = await attached(term);
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    send(event({ type: 'live' }));
    await until(() => inside(view).live);
    term.input('a');
    const keys = sent('send_input');
    expect(keys).toBeGreaterThan(0);
    send(output('x'.repeat(100_000)));
    send(event({ type: 'disconnected' }));
    // Before xterm.js read the output and the end of the connection.
    term.input('b');
    const sizes = sent('resize');
    const proposed = vi.spyOn(FitAddon.prototype, 'proposeDimensions').mockReturnValue({ cols: 30, rows: 8 });
    try {
      inside(view).fitToWindow();
    } finally {
      proposed.mockRestore();
    }
    expect(sent('send_input')).toBe(keys);
    expect(sent('resize')).toBe(sizes);
    await until(() => problems.some((problem) => problem !== null));
  });

  it('ends and says so when xterm.js refuses every write (round 19, finding 219)', async () => {
    const term = new Terminal({ cols: 40, rows: 6, allowProposedApi: true });
    const write = term.write.bind(term);
    let refuse = false;
    term.write = ((data: string | Uint8Array, callback?: () => void) => {
      if (refuse) throw new Error('write data discarded');
      write(data, callback);
    }) as Terminal['write'];
    const { view, problems, send } = await attached(term);
    send(event({ type: 'attached', cols: 40, rows: 6 }));
    send(event({ type: 'live' }));
    await until(() => inside(view).live);
    refuse = true;
    send(output('lost'));
    send(event({ type: 'ended', message: '모두 받았습니다.' }));
    send(event({ type: 'disconnected' }));

    expect(inside(view).live).toBe(false);
    expect(problems.at(-1)).toContain('모두 받았습니다.');
    expect(problems.at(-1)).toContain('그리지 못했습니다');
  });
});
