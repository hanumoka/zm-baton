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

/** Events from src-tauri/src/commands.rs `TermEvent`. */
type CoreEvent =
  | { type: 'shell_exited'; code: number | null }
  | { type: 'shell_started' }
  | { type: 'disconnected' }
  | { type: 'core_error'; message: string };

interface Hooks {
  /** Shows a problem with a retry button, or hides it with null. */
  onProblem(message: string | null): void;
}

/** Same as the core's scrollback (core/src/terminal.rs SCROLLBACK_LINES). */
const SCROLLBACK_LINES = 2000;

/**
 * The terminal in the window. xterm.js draws; the core holds the shell. Attaching asks the
 * core for its screen, then streams the live output. The core answers the terminal queries
 * it knows, so xterm.js leaves those unanswered (`coreAnswers`).
 */
export class TerminalView {
  private readonly term: Terminal;
  private readonly fit = new FitAddon();
  private readonly observer: ResizeObserver;
  private attached = false;
  private shell: ShellState = 'running';
  /** Counts attach attempts, so only the newest one's result is shown. */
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
      if (this.attached) void invoke('resize', { cols, rows }).catch(() => {});
    });
    this.observer = new ResizeObserver(() => this.fit.fit());
    this.observer.observe(host);
  }

  async attach(): Promise<void> {
    const attempt = ++this.attempt;
    this.attached = false;
    this.shell = 'running';
    this.term.reset();
    this.fit.fit();

    const onOutput = new Channel<ArrayBuffer>();
    onOutput.onmessage = (bytes) => this.term.write(new Uint8Array(bytes));
    const onEvent = new Channel<CoreEvent>();
    onEvent.onmessage = (event) => this.onCoreEvent(event);

    try {
      await invoke('attach', { cols: this.term.cols, rows: this.term.rows, onOutput, onEvent });
      if (attempt !== this.attempt) return;
      this.attached = true;
      this.hooks.onProblem(null);
      this.term.focus();
    } catch (error) {
      if (attempt !== this.attempt) return;
      this.hooks.onProblem(String(error));
    }
  }

  dispose(): void {
    this.observer.disconnect();
    this.term.dispose();
  }

  private input(data: string, toBytes: (data: string) => number[]): void {
    if (!this.attached) return;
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
      case 'shell_exited': {
        this.shell = 'ended';
        const code = event.code === null ? '' : ` (종료 코드 ${event.code})`;
        this.term.write(`\r\n[셸이 끝났습니다${code}. Enter를 누르면 새 셸을 엽니다.]\r\n`);
        break;
      }
      case 'disconnected':
        this.attached = false;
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
