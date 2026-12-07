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

import { DROPPED } from './messages';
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
  const retrying: boolean[] = [];
  let shown: readonly string[] = [];
  const view = new TerminalView(
    null,
    {
      onProblem: (problem) => problems.push(problem),
      onRetrying: (now) => retrying.push(now),
      onNotices: (notices) => (shown = notices),
    },
    term,
  );
  const before = tauri.channels.length;
  await view.attach();
  const channel = tauri.channels[before];
  return {
    view,
    problems,
    retrying,
    notices: () => shown,
    send: (data: ArrayBuffer) => channel.onmessage(data),
  };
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

/** Resolves once xterm.js read what was written before. */
const flush = (term: Terminal) => new Promise<void>((done) => term.write('', done));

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
    expect(problems.at(-1)).toContain('끝');
  });
});

describe('a window that gets output faster than it draws', () => {
  it('draws all of it, the last bytes too, and says nothing was dropped (round 18, finding 209)', async () => {
    const term = new Terminal({ cols: 80, rows: 5, scrollback: 10, allowProposedApi: true });
    const { problems, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 80, rows: 5 }));
    send(event({ type: 'live' }));
    // 60 MB at once, more than xterm.js keeps in its write queue (50,000,000).
    const chunk = encoder.encode(`${'x'.repeat(78)}\r\n`.repeat(12_500));
    for (let i = 0; i < 60; i++) send(output(chunk));
    send(output('timo-end-209\r\n'));
    send(event({ type: 'ended', message: '끝' }));
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));

    expect(lines(term).join('\n')).toContain('timo-end-209');
    expect(notices()).not.toContain(DROPPED);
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
    const { problems, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 40, rows: 6 }));
    send(event({ type: 'live' }));
    refuse = true;
    send(output('lost'));
    refuse = false;
    expect(notices()).toEqual([DROPPED]);
    send(event({ type: 'ended', message: '모두 받았습니다.' }));
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));

    // The warning says it again, so the notice goes.
    expect(problems.at(-1)).toContain('그리지 못했습니다');
    expect(notices()).toEqual([]);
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

describe("Timo's notices", () => {
  it('are said under the terminal, and every line of the last screen stays (round 20, finding 225)', async () => {
    const term = new Terminal({ cols: 80, rows: 30, allowProposedApi: true });
    const { problems, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 80, rows: 30 }));
    // KEEP-ME on line 4, the cursor on line 3.
    send(output('\x1b[4;1HKEEP-ME\x1b[3;1H'));
    send(event({ type: 'live' }));
    send(event({ type: 'shell_exited', code: 0 }));
    send(event({ type: 'ended', message: '끝났습니다.' }));
    await until(() => notices().length === 2);
    expect(notices()).toEqual(['셸이 끝났습니다 (종료 코드 0). Enter를 누르면 새 셸을 엽니다.', '티모: 끝났습니다.']);
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));

    const shown = lines(term);
    expect(shown[3]).toBe('KEEP-ME');
    expect(shown.join('')).not.toContain('끝났습니다');
    expect(problems.at(-1)).toContain('끝났습니다.');
    // Why the connection closed is in the warning; that the shell ended stays a notice, without
    // the key that no longer reaches a core (round 21, finding 237).
    expect(notices()).toEqual(['셸이 끝났습니다 (종료 코드 0).']);
  });

  it('leave the alternate screen whole, ended on its last line in a scroll region (round 20, finding 225)', async () => {
    const term = new Terminal({ cols: 80, rows: 30, allowProposedApi: true });
    const { problems, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 80, rows: 30 }));
    send(output('\x1b[?1049h\x1b[1;1HFIRST-ROW\x1b[29;30r\x1b[30;1H'));
    send(event({ type: 'live' }));
    send(event({ type: 'core_error', message: '문제' }));
    send(event({ type: 'ended', message: '끝' }));
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));

    expect(term.buffer.active.type).toBe('alternate');
    expect(lines(term)[0]).toBe('FIRST-ROW');
    expect(notices()).toEqual(['티모 코어: 문제']);
  });

  it('start again with the screen: a new shell, a new record', async () => {
    const term = new Terminal({ cols: 20, rows: 5, allowProposedApi: true });
    const { view, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    send(event({ type: 'shell_exited', code: null }));
    send(event({ type: 'live' }));
    await until(() => inside(view).live && notices().length > 0);
    expect(notices()).toEqual(['셸이 끝났습니다. Enter를 누르면 새 셸을 엽니다.']);
    send(output('\x1bc'));
    send(event({ type: 'shell_started' }));
    expect(notices()).toEqual([]);
    // A notice of the screen before the next record is not said on the next one.
    send(event({ type: 'core_error', message: '문제' }));
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    await flush(term);
    expect(notices()).toEqual([]);
  });

  it("are said once the output before them was read: the shell's end and Enter too (round 21, finding 237)", async () => {
    const term = new Terminal({ cols: 80, rows: 5, allowProposedApi: true });
    const { view, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 80, rows: 5 }));
    send(event({ type: 'live' }));
    await until(() => inside(view).live);
    const piece = new Uint8Array(64 * 1024).fill(0x78);
    for (let i = 0; i < 14; i++) send(output(piece));
    send(output('\r\ntimo-mark-237'));
    send(event({ type: 'shell_exited', code: 0 }));
    expect(notices()).toEqual([]);
    const restarts = sent('restart_shell');
    term.input('\r');
    expect(sent('restart_shell')).toBe(restarts);
    await until(() => notices().length > 0);
    expect(lines(term).join('\n')).toContain('timo-mark-237');
    expect(notices()).toEqual(['셸이 끝났습니다 (종료 코드 0). Enter를 누르면 새 셸을 엽니다.']);
  });

  it("say again that a new shell's screen misses output (round 21, finding 236)", async () => {
    const term = new Terminal({ cols: 20, rows: 5, allowProposedApi: true });
    const write = term.write.bind(term);
    let refuse = false;
    term.write = ((data: string | Uint8Array, callback?: () => void) => {
      if (refuse && typeof data !== 'string' && data.length > 0) throw new Error('write data discarded');
      write(data, callback);
    }) as Terminal['write'];
    const { notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    send(event({ type: 'live' }));
    refuse = true;
    send(output('lost'));
    refuse = false;
    expect(notices()).toEqual([DROPPED]);
    send(output('\x1bc'));
    send(event({ type: 'shell_started' }));
    expect(notices()).toEqual([]);
    refuse = true;
    send(output('lost again'));
    refuse = false;
    expect(notices()).toEqual([DROPPED]);
  });

  it('say that the screen misses output when xterm.js refuses a step of the record (round 20, finding 226)', async () => {
    const term = new Terminal({ cols: 20, rows: 5, allowProposedApi: true });
    const write = term.write.bind(term);
    let refuse = false;
    term.write = ((data: string | Uint8Array, callback?: () => void) => {
      if (refuse && data.length === 0) throw new Error('write data discarded');
      write(data, callback);
    }) as Terminal['write'];
    const { problems, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    send(event({ type: 'live' }));
    refuse = true;
    send(event({ type: 'resized', cols: 8, rows: 5 }));
    refuse = false;
    expect(notices()).toEqual([DROPPED]);
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));
    expect(problems.at(-1)).toContain('그리지 못했습니다');
  });
});

describe('a retry that fails', () => {
  it('says it with why the connection of the screen shown closed, until a new record (round 21, finding 235)', async () => {
    const term = new Terminal({ cols: 40, rows: 6, allowProposedApi: true });
    const write = term.write.bind(term);
    let refuse = false;
    term.write = ((data: string | Uint8Array, callback?: () => void) => {
      if (refuse && typeof data !== 'string' && data.length > 0) throw new Error('write data discarded');
      write(data, callback);
    }) as Terminal['write'];
    const { view, problems, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 40, rows: 6 }));
    send(event({ type: 'live' }));
    refuse = true;
    send(output('lost'));
    refuse = false;
    send(event({ type: 'ended', message: '모두 받았습니다.' }));
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));
    expect(notices()).toEqual([]);

    // The retry fails twice: the warning stays with what it says.
    for (const error of ['no core', 'still no core']) {
      vi.mocked(invoke).mockRejectedValueOnce(new Error(error));
      await view.attach();
      expect(problems.at(-1)).toContain(error);
      expect(problems.at(-1)).toContain('모두 받았습니다.');
      expect(problems.at(-1)).toContain('그리지 못했습니다');
    }

    // A connection the core refuses shows no record: the warning stays too.
    await view.attach();
    let channel = tauri.channels.at(-1)!;
    channel.onmessage(event({ type: 'refused', message: '거절' }));
    channel.onmessage(event({ type: 'disconnected' }));
    await until(() => (problems.at(-1) ?? '').includes('거절'));
    expect(problems.at(-1)).toContain('모두 받았습니다.');

    // A new record replaces the screen: its own end says only its own.
    await view.attach();
    const from = problems.length;
    channel = tauri.channels.at(-1)!;
    channel.onmessage(event({ type: 'attached', cols: 40, rows: 6 }));
    channel.onmessage(event({ type: 'live' }));
    channel.onmessage(event({ type: 'disconnected' }));
    await until(() => problems.slice(from).includes(null) && problems.at(-1) !== null);
    expect(problems.at(-1)).not.toContain('모두 받았습니다.');
    expect(problems.at(-1)).not.toContain('그리지 못했습니다');
  });
});

describe('a retry that runs', () => {
  it('keeps the warning, says it runs, and takes the warning away with a new record (round 22, finding 242)', async () => {
    const term = new Terminal({ cols: 40, rows: 6, allowProposedApi: true });
    const { view, problems, retrying, send } = await attached(term);
    send(event({ type: 'attached', cols: 40, rows: 6 }));
    send(event({ type: 'live' }));
    send(event({ type: 'ended', message: '모두 받았습니다.' }));
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));
    const warning = problems.at(-1);

    // The core took the request to attach, and has sent nothing yet.
    await view.attach();
    expect(problems.at(-1)).toBe(warning);
    expect(retrying.at(-1)).toBe(true);

    tauri.channels.at(-1)!.onmessage(event({ type: 'attached', cols: 40, rows: 6 }));
    expect(problems.at(-1)).toBeNull();
    expect(retrying.at(-1)).toBe(false);
  });
});

describe('a retry the core refuses', () => {
  it('ends there with the button back, saying both warnings, while the core keeps the connection (round 23, finding 255)', async () => {
    const term = new Terminal({ cols: 40, rows: 6, allowProposedApi: true });
    const { view, problems, retrying, send } = await attached(term);
    send(event({ type: 'attached', cols: 40, rows: 6 }));
    send(event({ type: 'live' }));
    send(event({ type: 'ended', message: '모두 받았습니다.' }));
    send(event({ type: 'disconnected' }));
    await until(() => problems.some((problem) => problem !== null));
    const warning = problems.at(-1)!;

    await view.attach();
    expect(retrying.at(-1)).toBe(true);
    tauri.channels.at(-1)!.onmessage(event({ type: 'refused', message: 'Timo is quitting' }));
    expect(retrying.at(-1)).toBe(false);
    expect(problems.at(-1)).toContain('티모 코어: Timo is quitting');
    expect(problems.at(-1)).toContain(warning);
  });

  it('leaves the keyboard with the retry when the window process answers the attach afterwards (round 24, finding 262)', async () => {
    const term = new Terminal({ cols: 40, rows: 6, allowProposedApi: true });
    const focus = vi.spyOn(term, 'focus');
    const view = new TerminalView(
      null,
      { onProblem: () => {}, onRetrying: () => {}, onNotices: () => {} },
      term,
    );
    let answer = () => {};
    vi.mocked(invoke).mockImplementationOnce(
      () => new Promise<undefined>((done) => (answer = () => done(undefined))),
    );
    const before = tauri.channels.length;
    const attaching = view.attach();
    tauri.channels[before].onmessage(event({ type: 'refused', message: 'Timo is quitting' }));
    answer();
    await attaching;
    expect(focus).not.toHaveBeenCalled();
    // An attach the core did not refuse gives the terminal the keyboard.
    await view.attach();
    expect(focus).toHaveBeenCalledTimes(1);
  });
});

describe('the keys a notice names', () => {
  it('are named once they work: a record read again says Enter from its live on (round 22, finding 243)', async () => {
    const term = new Terminal({ cols: 20, rows: 5, allowProposedApi: true });
    const { view, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    send(event({ type: 'shell_exited', code: 0 }));
    await until(() => notices().length > 0);
    expect(notices()).toEqual(['셸이 끝났습니다 (종료 코드 0).']);
    const restarts = sent('restart_shell');
    term.input('\r');
    expect(sent('restart_shell')).toBe(restarts);

    send(event({ type: 'live' }));
    await until(() => inside(view).live);
    expect(notices()).toEqual(['셸이 끝났습니다 (종료 코드 0). Enter를 누르면 새 셸을 엽니다.']);
    term.input('\r');
    expect(sent('restart_shell')).toBe(restarts + 1);
    // Enter does nothing while the new shell starts, and the notice no longer says it does.
    expect(notices()).toEqual(['셸이 끝났습니다 (종료 코드 0).']);
  });
});

describe('a restart', () => {
  it('fails only on its own answer, not on the error of a size asked for before (round 22, finding 245)', async () => {
    const term = new Terminal({ cols: 20, rows: 5, allowProposedApi: true });
    const { view, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    send(event({ type: 'live' }));
    send(event({ type: 'shell_exited', code: 0 }));
    await until(() => inside(view).live && notices().length > 0);
    const restarts = sent('restart_shell');

    // The error came before Enter, and is said once the output before it was read.
    send(event({ type: 'core_error', message: 'cannot resize the terminal: no' }));
    term.input('\r');
    expect(sent('restart_shell')).toBe(restarts + 1);
    await until(() => notices().length === 2);
    expect(notices()[1]).toBe('티모 코어: cannot resize the terminal: no');
    // Still starting: Enter does nothing.
    term.input('\r');
    expect(sent('restart_shell')).toBe(restarts + 1);

    send(event({ type: 'restart_failed', message: 'no shell' }));
    await until(() => notices().length === 3);
    expect(notices()[2]).toBe('새 셸을 열지 못했습니다: no shell. Enter를 누르면 다시 시도합니다.');
    term.input('\r');
    expect(sent('restart_shell')).toBe(restarts + 2);
  });

  it('that failed in the window process after the new shell started changes nothing (round 23, finding 257)', async () => {
    const term = new Terminal({ cols: 20, rows: 5, allowProposedApi: true });
    const { view, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    send(event({ type: 'live' }));
    send(event({ type: 'shell_exited', code: 0 }));
    await until(() => inside(view).live && notices().length > 0);
    let refuse: (error: unknown) => void = () => {};
    vi.mocked(invoke).mockImplementationOnce(
      () => new Promise((_, no) => (refuse = no)) as ReturnType<typeof invoke>,
    );
    term.input('\r');
    send(event({ type: 'shell_started' }));
    await until(() => notices().length === 0);
    refuse('late');
    await new Promise((done) => setTimeout(done, 0));
    expect(notices()).toEqual([]);
    const keys = sent('send_input');
    term.input('a');
    expect(sent('send_input')).toBe(keys + 1);
  });

  it('starts from the notices too, as Enter in the terminal does, and only once the shell ended (round 23, finding 256)', async () => {
    const term = new Terminal({ cols: 20, rows: 5, allowProposedApi: true });
    const { view, notices, send } = await attached(term);
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    send(event({ type: 'live' }));
    await until(() => inside(view).live);
    const keys = sent('send_input');
    expect(view.pressEnter()).toBe(false);
    expect(sent('send_input')).toBe(keys);

    send(event({ type: 'shell_exited', code: 0 }));
    await until(() => notices().length > 0);
    const restarts = sent('restart_shell');
    expect(view.pressEnter()).toBe(true);
    expect(sent('restart_shell')).toBe(restarts + 1);
    expect(view.pressEnter()).toBe(false);
    expect(sent('restart_shell')).toBe(restarts + 1);
  });
});

describe('the end of a connection behind a long queue', () => {
  it('stops keys and sizes as it comes, before the output ahead of it is handed over (round 20, finding 227)', async () => {
    const term = new Terminal({ cols: 20, rows: 5, allowProposedApi: true });
    const { view, problems, send } = await attached(term);
    send(event({ type: 'attached', cols: 20, rows: 5 }));
    send(event({ type: 'live' }));
    await until(() => inside(view).live);
    const [keys, sizes] = [sent('send_input'), sent('resize')];
    // 19 pieces of 64 KiB: more than the window hands xterm.js ahead, so the end waits in its
    // queue.
    const piece = new Uint8Array(64 * 1024).fill(0x78);
    for (let i = 0; i < 19; i++) send(output(piece));
    send(event({ type: 'disconnected' }));
    expect(inside(view).live).toBe(true);
    term.input('b');
    const proposed = vi.spyOn(FitAddon.prototype, 'proposeDimensions').mockReturnValue({ cols: 30, rows: 8 });
    try {
      inside(view).fitToWindow();
    } finally {
      proposed.mockRestore();
    }
    expect([sent('send_input'), sent('resize')]).toEqual([keys, sizes]);
    await until(() => problems.some((problem) => problem !== null));
  });
});
