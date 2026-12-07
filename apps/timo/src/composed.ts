/**
 * The text an input method gave up in xterm.js's input box that xterm.js has yet to send.
 *
 * xterm.js reads a syllable the input method gave up (`compositionend`) from its input box in a
 * task of its own, and empties that box as soon as the box loses the keyboard, and once it sent
 * text pasted. The browser gives the syllable up as the keyboard leaves, just before: a key of
 * the window's own, or a click in the bar, took the syllable away with the keyboard (round 23 of
 * the PR #64 review, finding 251; round 24, findings 260 and 261), and so did text pasted right
 * after it (round 25, finding 270). Told that xterm.js is about to empty the box (`emptying`),
 * this sends what xterm.js did not send yet; xterm.js then finds the box empty and sends nothing.
 *
 * xterm.js's right click puts the output selected in the box, to copy it from the menu: while
 * xterm.js still has a syllable to read from the box, it read that output as the syllable and
 * sent it to the shell (round 26, finding 281). The page holds the click back until xterm.js
 * read the box (`afterRead`). xterm.js also reads the box in a task of its own after a key the
 * input method has (key code 229) while none is composed, before a syllable begins: what a right
 * click put in the box then went to the shell too (round 27, finding 292). Such a key counts as
 * a task to wait for (`keyed`).
 *
 * The page calls `start`, `end` and `keyed` from listeners on the box added after xterm.js's own,
 * `sent` with all that xterm.js sends, and `emptying` and `afterRead` from listeners that come
 * before xterm.js's own (`TerminalView`).
 */
export class Composed {
  /** Where the text xterm.js has yet to send begins in the box; null while there is none. */
  private from: number | null = null;
  /** Where the syllable composed now began in the box. */
  private began = 0;
  /** How many syllables were given up: a task of xterm.js's is for the last one. */
  private given = 0;
  /** Whether the input method is composing a syllable now. */
  private composing = false;
  /** xterm.js's tasks that have yet to read the box, one for each syllable given up. */
  private tasks = 0;
  /** What waits until xterm.js read the box (`afterRead`). */
  private waiting: (() => void)[] = [];

  constructor(
    private readonly box: { readonly value: string },
    private readonly send: (text: string) => void,
  ) {}

  /** The input method begins a syllable (`compositionstart`). */
  start(): void {
    this.composing = true;
    this.began = this.box.value.length;
  }

  /**
   * The input method gave the syllable up (`compositionend`). xterm.js sends it in a task it
   * asked for just before, as its own listener came first; with a syllable given up before still
   * unsent, from where that one began.
   */
  end(): void {
    this.composing = false;
    this.from ??= this.began;
    const given = ++this.given;
    this.tasks += 1;
    // After xterm.js's task, asked for first: by then it sent the text, or found none.
    setTimeout(() => {
      this.tasks -= 1;
      if (this.given === given) this.from = null;
      this.goOn();
    }, 0);
  }

  /** A key the input method has (key code 229) came to the box: xterm.js, if no syllable is
   *  composed, reads the box in a task it asked for just before, as its own listener came first. */
  keyed(): void {
    this.tasks += 1;
    // After xterm.js's task, asked for first.
    setTimeout(() => {
      this.tasks -= 1;
      this.goOn();
    }, 0);
  }

  /** Whether xterm.js may still read a syllable from the box: one is composed, or one was given
   *  up or a key the input method has came, and xterm.js's task has yet to read the box. */
  get busy(): boolean {
    return this.composing || this.tasks > 0;
  }

  /** Calls `then` once xterm.js read every syllable given up from the box, and none is composed:
   *  now if that is so already. True if it waits. */
  afterRead(then: () => void): boolean {
    if (!this.busy) {
      then();
      return false;
    }
    this.waiting.push(then);
    return true;
  }

  private goOn(): void {
    if (this.busy) return;
    const waiting = this.waiting;
    this.waiting = [];
    for (const then of waiting) then();
  }

  /** xterm.js sent `data`: what it sent of the box's text is not sent again. */
  sent(data: string): void {
    if (this.from !== null && data.length > 0 && this.box.value.startsWith(data, this.from)) {
      this.from += data.length;
    }
  }

  /** xterm.js is about to empty the box, as it loses the keyboard or once text was pasted: what
   *  xterm.js did not send yet is sent now, before what is pasted. */
  emptying(): void {
    const from = this.from;
    this.from = null;
    if (from === null) return;
    const text = this.box.value.slice(from);
    if (text.length > 0) this.send(text);
  }
}
