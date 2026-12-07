import { Channel, invoke } from '@tauri-apps/api/core';
import { FitAddon } from '@xterm/addon-fit';
import { Unicode11Addon } from '@xterm/addon-unicode11';
import { Terminal } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';

import { Composed } from './composed';
import {
  CORE_QUERIES,
  type ShellState,
  binaryBytes,
  coreAnswers,
  inputAction,
  textBytes,
} from './input';
import { type CoreEvent, DROPPED, disconnectedText, type Message, readMessage } from './messages';
import { endRecord, resizeAt, startRecord, whenRead } from './replay';

interface Hooks {
  /** Shows a problem with a retry button, or hides it with null. */
  onProblem(message: string | null): void;
  /** A retry runs while the problem is shown: it stays, with that said instead of the button,
   *  until the retry shows a new record or fails (round 22 of the PR #64 review, finding 242). */
  onRetrying(retrying: boolean): void;
  /** Shows Timo's notices of the screen shown, oldest first; none hides them. */
  onNotices(notices: readonly string[]): void;
  /** A key the window takes before the terminal: true if it took it, and xterm.js then sends
   *  nothing for it (round 22 of the PR #64 review, finding 244). */
  onKey?(event: KeyboardEvent): boolean;
}

/** A notice of Timo's own; kept as an object, to take that one from the list. `key` says what a
 *  key does, shown only while that key does it: the record was read, the connection is open
 *  and the shell ended (round 21 of the PR #64 review, finding 237; round 22, finding 243). */
type Notice = { plain: string; key?: string };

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
 *
 * Timo's own notices (the shell ended, a problem of the core, why the connection closes, output
 * the screen could not draw) are shown under the terminal (`hooks.onNotices`), never written
 * into it. Written there, a notice took the place of the program's line below the cursor, and
 * in the alternate screen, which keeps no lines above it, its line feed scrolled the first
 * line away (round 20 of the PR #64 review, finding 225); its cursor save also took the one
 * the program had (finding 218, H-150). They are the notices of the screen shown: a new record
 * or a new shell starts a new list. Each is said once xterm.js read the output that came before
 * it (round 21, finding 237).
 */
export class TerminalView {
  private readonly term: Terminal;
  private readonly fit = new FitAddon();
  private readonly observer: ResizeObserver | null = null;
  /** What the input method gave up and xterm.js has yet to send (drawn terminals only). */
  private readonly composed: Composed | null = null;
  /** Takes away the listeners `composed` needs on the host. */
  private unlisten: (() => void) | null = null;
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
  /** The screen shown: a new record or a new shell starts another, with its own notices. */
  private screen = 0;
  /** The connection whose record is the screen shown. */
  private shownBy = 0;
  /**
   * Why the connection of the screen shown closed, as its warning said, the output the screen
   * could not draw too. Said again with what a retry says, until a new record replaces that
   * screen: a failed retry took the warning's place (round 21 of the PR #64 review, finding
   * 235).
   */
  private lastWords: string | null = null;
  /** The problem shown, if one is. */
  private problem: string | null = null;
  /** What the connections sent and xterm.js was not handed yet, in order. */
  private readonly queue: { attempt: number; message: Message }[] = [];
  /** Output handed to xterm.js and not parsed yet, in bytes. */
  private ahead = 0;
  private pumping = false;
  /** Timo's notices of the screen shown, oldest first. */
  private notices: Notice[] = [];
  /** The notice of why the connection closes, and that of output the screen shown could not
   *  draw: the warning at the end of the connection says them again, and they go from the list
   *  then. A new shell's screen has its own (round 21 of the PR #64 review, finding 236). */
  private reason: Notice | null = null;
  private droppedNotice: Notice | null = null;
  /**
   * The connection ended, and what it wrote before is still being read: keys and sizes are
   * not sent (round 19 of the PR #64 review, finding 220). Set as the end comes from the
   * channel, before the output in the queue ahead of it was handed to xterm.js (round 20,
   * finding 227).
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

    this.term.attachCustomKeyEventHandler((event) => !(this.hooks.onKey?.(event) ?? false));
    this.term.onData((data) => {
      this.composed?.sent(data);
      this.input(data, textBytes);
    });
    this.term.onBinary((data) => this.input(data, binaryBytes));
    if (host) {
      this.term.open(host);
      // After xterm.js's own listeners on its input box, which `open` added; and on the way to
      // the box, before xterm.js's own listeners empty it as it loses the keyboard or once text
      // was pasted.
      const box = this.term.textarea!;
      const composed = new Composed(box, (text) => this.input(text, textBytes));
      this.composed = composed;
      box.addEventListener('compositionstart', () => composed.start());
      box.addEventListener('compositionend', () => composed.end());
      box.addEventListener('keydown', (event) => {
        if (event.keyCode === 229) composed.keyed();
      });
      const left = (event: Event) => {
        if (event.target === box) composed.emptying();
      };
      // xterm.js pastes only what comes with clipboard data, whether the box or its own element
      // got it, and then empties the box (round 26, finding 283).
      const pasted = (event: Event) => {
        if (!(event as ClipboardEvent).clipboardData) return;
        if (event.target instanceof Node && this.term.element?.contains(event.target)) {
          composed.emptying();
        }
      };
      // A right click puts the output selected in the box, selected: a syllable composed then
      // took the place of that text, and xterm.js, which reads the syllable from the end of what
      // was in the box, sent nothing of it. Before xterm.js's listener, the selection goes to
      // its end, and the syllable comes after that text (round 25, finding 269); so does a
      // cursor in the middle of that text (round 26, finding 282).
      const unselect = (event: Event) => {
        const end = box.value.length;
        if (event.target !== box || (box.selectionStart === end && box.selectionEnd === end)) {
          return;
        }
        box.setSelectionRange(end, end);
      };
      // A right click while xterm.js has yet to read a syllable from the box waits until it
      // read it: xterm.js would put the output selected in the box first, and read that as the
      // syllable (round 26, finding 281). The browser's menu still opens at once; what it copies
      // is put in the box when the click comes to xterm.js, before anyone can choose Copy.
      // xterm.js clears its selection as it sends the syllable: the box then gets what was
      // selected at the click. The click goes no further if the keyboard left the box
      // meanwhile, as xterm.js would take it back (round 27, finding 293), or if another screen
      // came, which that selection was not on (finding 295).
      const again = new WeakSet<Event>();
      const rightClick = (event: Event) => {
        if (again.has(event) || !(event instanceof MouseEvent) || !composed.busy) return;
        event.stopPropagation();
        const target = event.target;
        const chosen = this.term.getSelection();
        const [attempt, screen] = [this.attempt, this.screen];
        const init: MouseEventInit = {
          bubbles: true,
          cancelable: true,
          button: event.button,
          buttons: event.buttons,
          clientX: event.clientX,
          clientY: event.clientY,
          screenX: event.screenX,
          screenY: event.screenY,
        };
        composed.afterRead(() => {
          if (
            attempt !== this.attempt ||
            screen !== this.screen ||
            box.ownerDocument.activeElement !== box ||
            !(target instanceof Node && target.isConnected)
          ) {
            return;
          }
          const later = new MouseEvent('contextmenu', init);
          again.add(later);
          target?.dispatchEvent(later);
          if (chosen.length > 0 && !this.term.hasSelection()) {
            box.value = chosen;
            box.select();
          }
        });
      };
      const listened: [string, (event: Event) => void][] = [
        ['blur', left],
        ['paste', pasted],
        ['compositionstart', unselect],
        ['contextmenu', rightClick],
      ];
      for (const [type, listener] of listened) host.addEventListener(type, listener, true);
      this.unlisten = () => {
        for (const [type, listener] of listened) host.removeEventListener(type, listener, true);
      };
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
    this.closed = false;

    // The problem shown stays until a new record replaces the screen it is about (`attached`).
    if (this.problem !== null) this.hooks.onRetrying(true);

    const channel = new Channel<ArrayBuffer>();
    channel.onmessage = (message) => {
      if (attempt !== this.attempt) return;
      const read = readMessage(new Uint8Array(message));
      if (read.kind === 'event' && read.event.type === 'disconnected') {
        // No key reaches a core from now on: no notice says what one does.
        this.closed = true;
        this.showNotices();
      }
      this.queue.push({ attempt, message: read });
      this.pump();
    };

    try {
      await invoke('attach', { onMessage: channel });
      if (attempt !== this.attempt) return;
      // Unless the core refused it before a record: the problem shown and its retry keep the
      // keyboard (round 24 of the PR #64 review, finding 262).
      if (this.refused !== null && attempt !== this.shownBy) return;
      this.term.focus();
    } catch (error) {
      if (attempt !== this.attempt) return;
      this.replaying = false;
      this.fitToWindow();
      this.showProblem(this.withLastWords(String(error)));
    }
  }

  /** Gives the terminal the keyboard. */
  focus(): void {
    this.term.focus();
  }

  /** Enter as typed in the terminal, if the notices say now what it does there (a new shell):
   *  true if it did that. Otherwise nothing, so that it never reaches a shell that runs. */
  pressEnter(): boolean {
    if (!this.endKeys()) return false;
    this.input('\r', textBytes);
    return true;
  }

  /** Whether the keys of an ended shell work now, and the notices say what they do. */
  private endKeys(): boolean {
    return this.live && !this.closed && this.shell === 'ended';
  }

  dispose(): void {
    this.attempt++;
    this.queue.length = 0;
    this.observer?.disconnect();
    this.unlisten?.();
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
      // xterm.js refused it.
      this.ahead -= bytes.length;
      this.refusedWrite();
    }
  }

  /** xterm.js refused a write of this connection: the screen shown misses it, which is said now
   *  and at the end of the connection. Once per screen: a new shell's screen says it again
   *  (round 21 of the PR #64 review, finding 236). */
  private refusedWrite(): void {
    if (this.droppedNotice) return;
    this.droppedNotice = this.say(DROPPED);
  }

  /** Says a notice under the terminal, after those of the screen shown, with what `key` does
   *  while it does it. */
  private say(plain: string, key?: string): Notice {
    const notice = { plain, key };
    this.notices = [...this.notices, notice];
    this.showNotices();
    return notice;
  }

  /**
   * Runs `said` once xterm.js read the output that came before, if the connection and the screen
   * are still those it is about. Said at once, the end of the shell, with Enter to start a new
   * one, came while 851,977 bytes of its last output were still being read (round 21 of the PR
   * #64 review, finding 237).
   */
  private inTurn(current: () => boolean, refused: () => void, said: () => void): void {
    const screen = this.screen;
    whenRead(this.term, () => current() && screen === this.screen, said, refused);
  }

  /** `text`, then why the connection of the screen shown closed (`lastWords`). */
  private withLastWords(text: string): string {
    return this.lastWords === null ? text : `${text}\n${this.lastWords}`;
  }

  /** Shows the notices, each with what its key does if that key does it now. A record read
   *  again said Enter would start a new shell before its `live`, and Enter did nothing then
   *  (round 22 of the PR #64 review, finding 243). */
  private showNotices(): void {
    const keys = this.endKeys();
    this.hooks.onNotices(
      this.notices.map(({ plain, key }) => (keys && key !== undefined ? `${plain} ${key}` : plain)),
    );
  }

  private showProblem(text: string | null): void {
    this.problem = text;
    this.hooks.onProblem(text);
    this.hooks.onRetrying(false);
  }

  /** The screen shown starts again: a new record, or a new shell. */
  private clearNotices(): void {
    this.screen++;
    this.notices = [];
    this.reason = null;
    this.droppedNotice = null;
    this.showNotices();
  }

  /**
   * Sizes the terminal to the window. While attached, asks the core, which answers with
   * `resized` at its place in the output; while the record is read, waits for `live`; with no
   * connection, sizes the terminal at once.
   */
  private fitToWindow(): void {
    if (this.replaying) return;
    if (!this.live || this.closed) {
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
        // Stays 'starting' until the core says a new shell runs, or says why not. Enter does
        // nothing meanwhile, and no notice says it would.
        this.shell = 'starting';
        this.showNotices();
        const attempt = this.attempt;
        const screen = this.screen;
        // Only while this restart is still awaited on the same screen: a failure that came
        // after the new shell started took that shell's keys away (round 23 of the PR #64
        // review, finding 257).
        void invoke('restart_shell').catch((error) => {
          if (attempt === this.attempt && screen === this.screen && this.shell === 'starting') {
            this.restartFailed(String(error));
          }
        });
        break;
      }
      case 'ignore':
        break;
    }
  }

  private onCoreEvent(event: CoreEvent, attempt: number): void {
    const current = () => attempt === this.attempt;
    const refused = () => {
      if (current()) this.refusedWrite();
    };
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
        this.shownBy = attempt;
        this.lastWords = null;
        this.clearNotices();
        // A new record replaces the screen the problem shown was about (finding 242).
        if (this.problem !== null) this.showProblem(null);
        startRecord(this.term, event.cols, event.rows, current, refused);
        break;
      case 'resized':
        resizeAt(this.term, event.cols, event.rows, current, refused);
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
            this.showNotices();
          },
          refused,
        );
        break;
      }
      case 'shell_exited': {
        // At its place in the output, live or within the record: a window that reads the
        // record says it too. Enter starts a new shell once the last output was read, and the
        // notice says so from `live` on.
        const code = event.code === null ? '' : ` (종료 코드 ${event.code})`;
        this.inTurn(current, refused, () => {
          this.shell = 'ended';
          this.say(`셸이 끝났습니다${code}.`, 'Enter를 누르면 새 셸을 엽니다.');
        });
        break;
      }
      case 'disconnected':
        // Once xterm.js read what this connection wrote before it, so a size change or a
        // notice that came before still takes place (round 18 of the PR #64 review, finding
        // 208: the connection ended at once, and the last size change was skipped). Unless
        // another attach began meanwhile. Keys and sizes stopped as it came (`closed`, findings
        // 220 and 227). The terminal keeps its size (`shown`, finding 216).
        this.closed = true;
        whenRead(
          this.term,
          current,
          () => {
            this.attempt++;
            this.live = false;
            this.replaying = false;
            const words = disconnectedText(this.refused, this.droppedNotice !== null);
            // No key reaches a core now: a notice says only what happened (finding 237).
            this.notices = this.notices.filter(
              (notice) => notice !== this.reason && notice !== this.droppedNotice,
            );
            this.reason = null;
            this.droppedNotice = null;
            this.showNotices();
            if (attempt === this.shownBy) {
              this.lastWords = words;
              this.showProblem(words);
            } else {
              this.showProblem(this.withLastWords(words));
            }
          },
          refused,
        );
        break;
      case 'shell_started':
        this.shell = 'running';
        this.clearNotices();
        break;
      case 'refused':
        // Kept for the warning if the connection then closes.
        this.refused = event.message;
        if (attempt !== this.shownBy) {
          // This connection shows no record: the attach ended here, as one that failed. The
          // retry button comes back, with the warning about the screen shown; the core may
          // keep the connection open (round 23 of the PR #64 review, finding 255).
          this.replaying = false;
          this.fitToWindow();
          this.showProblem(this.withLastWords(`티모 코어: ${event.message}`));
          break;
        }
        this.inTurn(current, refused, () => {
          this.reason = this.say(`티모 코어: ${event.message}`);
        });
        break;
      case 'let_go':
      // The window let go of the terminal to end it (round 16 of the PR #64 review, finding
      // 189), or the core ended it and sent this window all of its output first (round 17,
      // finding 197): the connection closes next.
      case 'ended':
        this.refused = event.message;
        this.inTurn(current, refused, () => {
          this.reason = this.say(`티모: ${event.message}`);
        });
        break;
      case 'core_error':
        // Never the answer to a restart: a size asked for before Enter failed, and its error,
        // said once the output before it was read, was taken for the restart's (round 22 of the
        // PR #64 review, finding 245).
        this.inTurn(current, refused, () => {
          this.say(`티모 코어: ${event.message}`);
        });
        break;
      case 'restart_failed':
        this.inTurn(current, refused, () => this.restartFailed(event.message));
        break;
    }
  }

  /** A new shell could not be started: Enter tries again. */
  private restartFailed(message: string): void {
    this.shell = 'ended';
    this.say(`새 셸을 열지 못했습니다: ${message}.`, 'Enter를 누르면 다시 시도합니다.');
  }
}
