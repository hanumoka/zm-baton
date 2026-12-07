import { Channel, invoke } from '@tauri-apps/api/core';
import { FitAddon } from '@xterm/addon-fit';
import { Unicode11Addon } from '@xterm/addon-unicode11';
import { Terminal } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';

import {
  CORE_QUERIES,
  type ShellState,
  binaryBytes,
  coreAnswers,
  inputAction,
  textBytes,
} from './input';
import {
  type CoreEvent,
  DROPPED,
  type Message,
  disconnectedText,
  notice,
  readMessage,
} from './messages';
import { endRecord, resizeAt, startRecord, whenRead } from './replay';

interface Hooks {
  /** Shows a problem with a retry button, or hides it with null. */
  onProblem(message: string | null): void;
}

/** Same as the core's scrollback (core/src/terminal.rs SCROLLBACK_LINES). */
const SCROLLBACK_LINES = 2000;

/**
 * How far ahead of what xterm.js parsed the window hands it output, in bytes. xterm.js 6.0.0
 * throws a write away once more than 50,000,000 wait in its queue (`WriteBuffer`), and a
 * window that got output faster than it drew it lost the rest. What comes beyond this waits
 * in the window's own queue, in order with the events (round 18 of the PR #64 review,
 * finding 209).
 */
const AHEAD = 1024 * 1024;


/**
 * The terminal in the window. xterm.js draws; the core holds the shell.
 *
 * Attaching reads the core's record of the output into this terminal the way a window that
 * stayed attached read it (core/src/restore.rs, zm-docs DEC-0291):
 * 1. `attached`: reset, and take the size the record began with;
 * 2. output and `resized`, in order;
 * 3. `live`: ask the core for the size the window has room for.
 *
 * Until `live` the terminal belongs to the record: keys are not sent, the window's size is
 * not asked for, and the answers xterm.js gives to queries in the record are dropped. Each
 * step happens between the bytes it came between (`replay`).
 *
 * While attached, the terminal changes size only when the core says `resized`, at that place
 * in the output; the window only asks. So it reads every byte at the size the record has for
 * it, and a window that attaches later reads the same.
 *
 * Every attach starts a new connection number, and so does the end of one (disconnected, once
 * xterm.js read what came before it, or the view closed). Messages and write callbacks of an
 * earlier number change nothing.
 *
 * What the connection sends goes through the window's queue in order: xterm.js gets output
 * no further than `AHEAD` ahead of what it parsed, and an event once the output before it was
 * handed over.
 *
 * The core answers the terminal queries it knows, so xterm.js leaves those unanswered
 * (`coreAnswers`).
 */
export class TerminalView {
  private readonly term: Terminal;
  private readonly fit = new FitAddon();
  private readonly observer: ResizeObserver | null = null;
  /** The record has been read and the connection is open: keys and sizes go to the core. */
  private live = false;
  /** From an attach until its record has been read: the record decides the size. */
  private replaying = false;
  private shell: ShellState = 'running';
  /** The connection number: only the current connection's messages and callbacks count. */
  private attempt = 0;
  /** The record number within the connection: a `live` counts only for its own record. */
  private record = 0;
  /** Why the core did not attach this connection, if it said; kept for the warning. */
  private refused: string | null = null;
  /** What the connections sent and xterm.js was not handed yet, in order. */
  private readonly queue: { attempt: number; message: Message }[] = [];
  /** Output handed to xterm.js and not parsed yet, in bytes. */
  private ahead = 0;
  private pumping = false;
  /** xterm.js refused output of this connection: the screen does not show all it got. */
  private dropped = false;
  /**
   * The connection ended, and what it wrote before is still being read: keys and sizes are
   * not sent (round 19 of the PR #64 review, finding 220).
   */
  private closed = false;
  /**
   * A record was shown. From then on the window does not size the terminal itself while no
   * connection is live: xterm.js drops the lines below the cursor when the terminal gets
   * fewer rows, and the last screen of a connection that ended was lost that way (round 19,
   * finding 216). The next record sets its own size.
   */
  private shown = false;

  /**
   * `host` is where the terminal is drawn; with none (in tests) it is not drawn, and `term`
   * is the terminal to use.
   */
  constructor(
    host: HTMLElement | null,
    private readonly hooks: Hooks,
    term?: Terminal,
  ) {
    this.term =
      term ??
      new Terminal({
        allowProposedApi: true,
        cursorBlink: true,
        fontFamily:
          '"Cascadia Mono", Consolas, Menlo, "SF Mono", D2Coding, "Malgun Gothic", "Apple SD Gothic Neo", monospace',
        fontSize: 14,
        scrollback: SCROLLBACK_LINES,
        theme: { background: '#1b1d21' },
      });
    this.term.loadAddon(this.fit);
    this.term.loadAddon(new Unicode11Addon());
    this.term.unicode.activeVersion = '11';

    for (const id of CORE_QUERIES) {
      const prefix = 'prefix' in id ? id.prefix : '';
      this.term.parser.registerCsiHandler(id, (params) => coreAnswers(prefix, id.final, params));
    }

    this.term.onData((data) => this.input(data, textBytes));
    this.term.onBinary((data) => this.input(data, binaryBytes));
    if (host) {
      this.term.open(host);
      this.fit.fit();
      this.observer = new ResizeObserver(() => this.fitToWindow());
      this.observer.observe(host);
    }
  }

  async attach(): Promise<void> {
    const attempt = ++this.attempt;
    this.live = false;
    this.replaying = true;
    this.shell = 'running';
    this.refused = null;
    this.dropped = false;
    this.closed = false;

    const channel = new Channel<ArrayBuffer>();
    channel.onmessage = (message) => {
      if (attempt !== this.attempt) return;
      this.queue.push({ attempt, message: readMessage(new Uint8Array(message)) });
      this.pump();
    };

    try {
      await invoke('attach', { onMessage: channel });
      if (attempt !== this.attempt) return;
      this.hooks.onProblem(null);
      this.term.focus();
    } catch (error) {
      if (attempt !== this.attempt) return;
      this.replaying = false;
      this.fitToWindow();
      this.hooks.onProblem(String(error));
    }
  }

  dispose(): void {
    this.attempt++;
    this.queue.length = 0;
    this.observer?.disconnect();
    this.term.dispose();
  }

  /**
   * Hands what the connection sent to xterm.js in order, output no further than `AHEAD`
   * ahead of what it parsed; the rest goes on as xterm.js parses. What a connection that
   * ended sent is dropped.
   */
  private pump(): void {
    if (this.pumping) return;
    this.pumping = true;
    try {
      while (this.ahead <= AHEAD) {
        const next = this.queue.shift();
        if (!next) break;
        if (next.attempt !== this.attempt) continue;
        if (next.message.kind === 'output') this.write(next.message.bytes);
        else this.onCoreEvent(next.message.event, next.attempt);
      }
    } finally {
      this.pumping = false;
    }
  }

  private write(bytes: Uint8Array): void {
    this.ahead += bytes.length;
    try {
      this.term.write(bytes, () => {
        this.ahead -= bytes.length;
        this.pump();
      });
    } catch {
      // xterm.js refused it. The screen misses it, and says so, now and at the end.
      this.ahead -= bytes.length;
      if (!this.dropped) {
        this.dropped = true;
        this.say(`티모: ${DROPPED}`);
      }
    }
  }

  /**
   * Writes a notice. One xterm.js refuses is missing from the screen, which is said at the
   * end of the connection, in the warning over the window (round 19 of the PR #64 review,
   * finding 219).
   */
  private say(text: string): void {
    try {
      this.term.write(notice(text));
    } catch {
      this.dropped = true;
    }
  }

  /**
   * Sizes the terminal to the window. While attached, asks the core, which answers with
   * `resized` at its place in the output; while the record is read, waits for `live`; with no
   * connection, sizes the terminal at once.
   */
  private fitToWindow(): void {
    if (this.replaying || this.closed) return;
    if (!this.live) {
      if (!this.shown) this.fit.fit();
      return;
    }
    const size = this.fit.proposeDimensions();
    if (size && Number.isFinite(size.cols) && Number.isFinite(size.rows)) {
      this.sendSize(size.cols, size.rows);
    }
  }

  private sendSize(cols: number, rows: number): void {
    void invoke('resize', { cols, rows }).catch(() => {});
  }

  private input(data: string, toBytes: (data: string) => number[]): void {
    if (!this.live || this.closed) return;
    switch (inputAction(this.shell, data)) {
      case 'send':
        void invoke('send_input', { data: toBytes(data) }).catch(() => {});
        break;
      case 'restart': {
        // Stays 'starting' until the core says a new shell runs, or says why not.
        this.shell = 'starting';
        const attempt = this.attempt;
        void invoke('restart_shell').catch((error) => {
          if (attempt === this.attempt) this.restartFailed(String(error));
        });
        break;
      }
      case 'ignore':
        break;
    }
  }

  private onCoreEvent(event: CoreEvent, attempt: number): void {
    const current = () => attempt === this.attempt;
    switch (event.type) {
      case 'attached':
        // The terminal belongs to the record again until its `live`, also if this
        // connection was live: keys and sizes wait. The record says again whether the shell
        // ended (`shell_exited` at its place), and an earlier record's `live` that is still
        // waiting for the write queue changes nothing.
        this.record++;
        this.live = false;
        this.replaying = true;
        this.shell = 'running';
        this.shown = true;
        startRecord(this.term, event.cols, event.rows, current);
        break;
      case 'resized':
        resizeAt(this.term, event.cols, event.rows, current);
        break;
      case 'live': {
        // Once per record: a second `live` changes nothing.
        const record = this.record;
        endRecord(
          this.term,
          () => current() && record === this.record && !this.live,
          () => {
            this.replaying = false;
            this.live = true;
            this.fitToWindow();
          },
        );
        break;
      }
      case 'shell_exited': {
        // At its place in the output, live or within the record, so a later size change
        // wraps the notice the same way for every window.
        this.shell = 'ended';
        const code = event.code === null ? '' : ` (종료 코드 ${event.code})`;
        this.say(`셸이 끝났습니다${code}. Enter를 누르면 새 셸을 엽니다.`);
        break;
      }
      case 'disconnected':
        // Once xterm.js read what this connection wrote before it, so a size change or a
        // notice that came before still takes place (round 18 of the PR #64 review, finding
        // 208: the connection ended at once, and the last size change was skipped). Unless
        // another attach began meanwhile. Keys and sizes stop at once (finding 220). The
        // terminal keeps its size (`shown`, finding 216).
        this.closed = true;
        whenRead(this.term, current, () => {
          this.attempt++;
          this.live = false;
          this.replaying = false;
          this.hooks.onProblem(disconnectedText(this.refused, this.dropped));
        });
        break;
      case 'shell_started':
        this.shell = 'running';
        break;
      case 'refused':
        // Said in the terminal, and kept for the warning if the connection then closes.
        this.refused = event.message;
        this.say(`티모 코어: ${event.message}`);
        break;
      case 'let_go':
      // The window let go of the terminal to end it (round 16 of the PR #64 review, finding
      // 189), or the core ended it and sent this window all of its output first (round 17,
      // finding 197): the connection closes next.
      case 'ended':
        this.refused = event.message;
        this.say(`티모: ${event.message}${this.dropped ? ` ${DROPPED}` : ''}`);
        break;
      case 'core_error':
        if (this.shell === 'starting') {
          this.restartFailed(event.message);
        } else {
          this.say(`티모 코어: ${event.message}`);
        }
        break;
    }
  }

  /** A new shell could not be started: Enter tries again. */
  private restartFailed(message: string): void {
    this.shell = 'ended';
    this.say(`새 셸을 열지 못했습니다: ${message}. Enter를 누르면 다시 시도합니다.`);
  }
}
