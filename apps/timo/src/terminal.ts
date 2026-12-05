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
import { type CoreEvent, readMessage } from './messages';
import { endRecord, resizeInRecord, startRecord } from './replay';

interface Hooks {
  /** Shows a problem with a retry button, or hides it with null. */
  onProblem(message: string | null): void;
}

/** Same as the core's scrollback (core/src/terminal.rs SCROLLBACK_LINES). */
const SCROLLBACK_LINES = 2000;

/**
 * The terminal in the window. xterm.js draws; the core holds the shell.
 *
 * Attaching reads the core's record of the output into this terminal the way a window that
 * stayed attached read it (core/src/restore.rs):
 * 1. `attached`: reset, and take the size the record began with;
 * 2. output and `resized`, in order;
 * 3. `live`: fit the window again and tell the core this size.
 *
 * Until `live` the terminal belongs to the record: keys are not sent, the window's size is
 * not applied, and the answers xterm.js gives to queries in the record are dropped. Each step
 * happens between the bytes it came between (`replay`).
 *
 * The core answers the terminal queries it knows, so xterm.js leaves those unanswered
 * (`coreAnswers`).
 */
export class TerminalView {
  private readonly term: Terminal;
  private readonly fit = new FitAddon();
  private readonly observer: ResizeObserver;
  /** The record has been read and the connection is open: keys and sizes go to the core. */
  private live = false;
  /** From an attach until its record has been read: the record decides the size. */
  private replaying = false;
  private shell: ShellState = 'running';
  /** Counts attach attempts, so only the newest one's messages and result count. */
  private attempt = 0;

  constructor(
    host: HTMLElement,
    private readonly hooks: Hooks,
  ) {
    this.term = new Terminal({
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
    this.term.open(host);
    this.fit.fit();

    for (const id of CORE_QUERIES) {
      const prefix = 'prefix' in id ? id.prefix : '';
      this.term.parser.registerCsiHandler(id, (params) => coreAnswers(prefix, id.final, params));
    }

    this.term.onData((data) => this.input(data, textBytes));
    this.term.onBinary((data) => this.input(data, binaryBytes));
    this.term.onResize(({ cols, rows }) => {
      if (this.live) this.sendSize(cols, rows);
    });
    this.observer = new ResizeObserver(() => {
      if (!this.replaying) this.fit.fit();
    });
    this.observer.observe(host);
  }

  async attach(): Promise<void> {
    const attempt = ++this.attempt;
    this.live = false;
    this.replaying = true;
    this.shell = 'running';

    const channel = new Channel<ArrayBuffer>();
    channel.onmessage = (message) => {
      if (attempt !== this.attempt) return;
      const read = readMessage(new Uint8Array(message));
      if (read.kind === 'output') this.term.write(read.bytes);
      else this.onCoreEvent(read.event);
    };

    try {
      await invoke('attach', { onMessage: channel });
      if (attempt !== this.attempt) return;
      this.hooks.onProblem(null);
      this.term.focus();
    } catch (error) {
      if (attempt !== this.attempt) return;
      this.replaying = false;
      this.fit.fit();
      this.hooks.onProblem(String(error));
    }
  }

  dispose(): void {
    this.observer.disconnect();
    this.term.dispose();
  }

  private sendSize(cols: number, rows: number): void {
    void invoke('resize', { cols, rows }).catch(() => {});
  }

  private input(data: string, toBytes: (data: string) => number[]): void {
    if (!this.live) return;
    switch (inputAction(this.shell, data)) {
      case 'send':
        void invoke('send_input', { data: toBytes(data) }).catch(() => {});
        break;
      case 'restart':
        // Stays 'starting' until the core says a new shell runs, or says why not.
        this.shell = 'starting';
        void invoke('restart_shell').catch((error) => this.restartFailed(String(error)));
        break;
      case 'ignore':
        break;
    }
  }

  private onCoreEvent(event: CoreEvent): void {
    switch (event.type) {
      case 'attached':
        startRecord(this.term, event.cols, event.rows);
        break;
      case 'resized':
        resizeInRecord(this.term, event.cols, event.rows);
        break;
      case 'live':
        endRecord(this.term, () => {
          this.replaying = false;
          this.fit.fit();
          this.live = true;
          // Always, even if the size did not change here: the core may have another one.
          this.sendSize(this.term.cols, this.term.rows);
        });
        break;
      case 'shell_exited': {
        this.shell = 'ended';
        const code = event.code === null ? '' : ` (종료 코드 ${event.code})`;
        this.term.write(`\r\n[셸이 끝났습니다${code}. Enter를 누르면 새 셸을 엽니다.]\r\n`);
        break;
      }
      case 'disconnected':
        this.live = false;
        this.replaying = false;
        this.hooks.onProblem('티모 코어와 연결이 끊겼습니다. 코어가 끝났을 수 있습니다.');
        break;
      case 'shell_started':
        this.shell = 'running';
        break;
      case 'core_error':
        if (this.shell === 'starting') {
          this.restartFailed(event.message);
        } else {
          this.term.write(`\r\n[티모 코어: ${event.message}]\r\n`);
        }
        break;
    }
  }

  /** A new shell could not be started: Enter tries again. */
  private restartFailed(message: string): void {
    this.shell = 'ended';
    this.term.write(`\r\n[새 셸을 열지 못했습니다: ${message}. Enter를 누르면 다시 시도합니다.]\r\n`);
  }
}
