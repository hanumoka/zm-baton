/**
 * The text an input method gave up in xterm.js's input box that xterm.js has yet to send.
 *
 * xterm.js reads a syllable the input method gave up (`compositionend`) from its input box in a
 * task of its own, and empties that box as soon as the box loses the keyboard. The browser gives
 * the syllable up as the keyboard leaves, just before: a key of the window's own, or a click in
 * the bar, took the syllable away with the keyboard (round 23 of the PR #64 review, finding 251;
 * round 24, findings 260 and 261). Told that the box is about to lose the keyboard (`leaving`),
 * before xterm.js empties it, this sends what xterm.js did not send yet; xterm.js then finds the
 * box empty and sends nothing.
 *
 * The page calls `start` and `end` from listeners on the box added after xterm.js's own,
 * `sent` with all that xterm.js sends, and `leaving` from a listener that comes before
 * xterm.js's own (`TerminalView`).
 */
export class Composed {
  /** Where the text xterm.js has yet to send begins in the box; null while there is none. */
  private from: number | null = null;
  /** Where the syllable composed now began in the box. */
  private began = 0;
  /** How many syllables were given up: a task of xterm.js's is for the last one. */
  private given = 0;

  constructor(
    private readonly box: { readonly value: string },
    private readonly send: (text: string) => void,
  ) {}

  /** The input method begins a syllable (`compositionstart`). */
  start(): void {
    this.began = this.box.value.length;
  }

  /**
   * The input method gave the syllable up (`compositionend`). xterm.js sends it in a task it
   * asked for just before, as its own listener came first; with a syllable given up before still
   * unsent, from where that one began.
   */
  end(): void {
    this.from ??= this.began;
    const given = ++this.given;
    // After xterm.js's task, asked for first: by then it sent the text, or found none.
    setTimeout(() => {
      if (this.given === given) this.from = null;
    }, 0);
  }

  /** xterm.js sent `data`: what it sent of the box's text is not sent again. */
  sent(data: string): void {
    if (this.from !== null && data.length > 0 && this.box.value.startsWith(data, this.from)) {
      this.from += data.length;
    }
  }

  /** The box is about to lose the keyboard, and xterm.js to empty it: what it did not send yet
   *  is sent now. */
  leaving(): void {
    const from = this.from;
    this.from = null;
    if (from === null) return;
    const text = this.box.value.slice(from);
    if (text.length > 0) this.send(text);
  }
}
