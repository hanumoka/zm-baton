import { useEffect, useLayoutEffect, useRef, useState } from 'react';

import { type Move, composing, moved, windowKey } from './keys';
import { TerminalView } from './terminal';

/**
 * One window, one terminal (zm-docs DEC-0289). Under the terminal, a bar of a fixed height says
 * what Timo has to say: a problem of the connection with a retry, then Timo's notices, the
 * newest first; what does not fit scrolls. The bar never covers the terminal, so the last
 * screen can be read and selected while a problem is shown, and never changes the terminal's
 * size (round 20 of the PR #64 review, findings 225 and 230). A terminal larger than the window
 * scrolls (round 21, finding 234). While earlier notices are read, a button says that a newer one
 * came, and goes to it (finding 239). While a retry runs, the problem stays with that said
 * (round 22, finding 242). The keyboard reaches the bar and moves a larger terminal (`keys`,
 * finding 244).
 */
type WindowKey = Move | 'notices';

export function App() {
  const host = useRef<HTMLDivElement>(null);
  const screen = useRef<HTMLDivElement>(null);
  const said = useRef<HTMLDivElement>(null);
  const view = useRef<TerminalView | null>(null);
  /** A key of the window's own pressed while the input method still had a syllable. */
  const pending = useRef<WindowKey | null>(null);
  /** That key, once the input method gave the syllable up, until it acts in a task of its own. */
  const waiting = useRef<{ key: WindowKey; task: number } | null>(null);
  /** The part of the bar that has the keyboard, kept as it goes with the keyboard: null once
   *  the keyboard left it while it stayed. */
  const lastInBar = useRef<Element | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);
  const [notices, setNotices] = useState<readonly string[]>([]);
  const [unseen, setUnseen] = useState(false);

  useEffect(() => {
    const terminal = new TerminalView(host.current!, {
      onProblem: setProblem,
      onRetrying: setRetrying,
      onNotices: setNotices,
      onKey: takeKey,
    });
    view.current = terminal;
    void terminal.attach();
    // A key pressed while a syllable was composed acts once the input method gave it up, in a
    // task of its own: the browser is still placing the text cursor in the terminal's input box
    // as this event is dispatched (round 23 of the PR #64 review, finding 251).
    const composed = () => {
      const key = pending.current;
      pending.current = null;
      if (key === null) return;
      const task = window.setTimeout(() => {
        waiting.current = null;
        act(key);
      }, 0);
      waiting.current = { key, task };
    };
    const box = host.current!;
    box.addEventListener('compositionend', composed);
    return () => {
      box.removeEventListener('compositionend', composed);
      terminal.dispose();
    };
  }, []);

  // A part of the bar that had the keyboard went (a button the bar no longer shows): the
  // keyboard goes to the bar, or to the terminal while the bar says nothing. It had gone to the
  // page, where no key reached the terminal (round 23 of the PR #64 review, finding 254). Not
  // when the keyboard had left it before: what was chosen then stays (round 24, finding 263).
  useLayoutEffect(() => {
    const was = lastInBar.current;
    if (was === null || was.isConnected) return;
    lastInBar.current = null;
    if (document.activeElement !== null && document.activeElement !== document.body) return;
    if (said.current?.textContent) said.current.focus();
    else view.current?.focus();
  });

  // Something new is said at the top of the bar while it is scrolled down.
  useLayoutEffect(() => {
    const bar = said.current;
    setUnseen(bar !== null && bar.scrollTop > 0 && (problem !== null || notices.length > 0));
  }, [problem, notices]);

  /** Whether `key` does something now: the bar says something, or the terminal can move. */
  function acts(key: WindowKey): boolean {
    if (key === 'notices') return Boolean(said.current?.textContent);
    return screen.current !== null && moved(key, screen.current) !== null;
  }

  function act(key: WindowKey): void {
    if (!acts(key)) return;
    if (key === 'notices') {
      said.current!.focus();
      // The terminal's input box kept the text cursor: what the input method still sent would
      // go there, and take the keyboard back to the terminal (round 24, finding 260). Text
      // selected elsewhere, in the bar, stays selected (round 25, finding 276).
      const selection = window.getSelection();
      if (selection?.anchorNode && host.current?.contains(selection.anchorNode)) {
        selection.removeAllRanges();
      }
      return;
    }
    const to = moved(key, screen.current!)!;
    screen.current!.scrollTo({ left: to[0], top: to[1] });
  }

  /**
   * A key of the window's own, taken before the terminal, or false to leave it to it. One
   * pressed while the input method composes waits for it to give the syllable up (`composed`).
   * Any other acts at once: the syllable that xterm.js has yet to send then still reaches the
   * shell, once (`Composed`; round 24 of the PR #64 review, finding 260).
   */
  function takeKey(event: KeyboardEvent): boolean {
    const key = windowKey(event);
    if (event.type === 'keydown') {
      // A later key: what waited for the input method is dropped.
      pending.current = null;
      if (keyBeforeTask(event)) return true;
    }
    if (key === null || !acts(key)) return false;
    if (composing(event)) {
      // The input method has the key: it gives up its syllable, and the key acts then. Not
      // prevented, so that it can.
      if (event.type === 'keydown') pending.current = key;
      return true;
    }
    if (event.type === 'keydown') act(key);
    event.preventDefault();
    return true;
  }

  /**
   * A key pressed before the key that waited for the input method acted: that one acts now. If
   * it took the keyboard to the bar, this key is the bar's, and none reaches the terminal. It had
   * reached the shell that runs, an Enter too (round 24 of the PR #64 review, finding 260). True
   * if this key was taken so.
   *
   * The key still goes to the terminal's input box, where the bar's own listener does not hear
   * it: what that listener does with Escape and Enter is done here. Any other key is left to the
   * browser, which then does with it what it does in the bar, as the bar has the keyboard now:
   * the arrows and Page Up/Down scroll the bar, Tab goes on from it, and a key of the window's
   * own does nothing of the window's (measured in Edge). They had all been dropped, and a key
   * that moves the terminal moved it (round 25, finding 272).
   */
  function keyBeforeTask(event: KeyboardEvent): boolean {
    const early = waiting.current;
    if (early === null) return false;
    clearTimeout(early.task);
    waiting.current = null;
    act(early.key);
    if (document.activeElement !== said.current) return false;
    if (event.key === 'Escape' && !composing(event)) {
      event.preventDefault();
      view.current?.focus();
    } else if (event.key === 'Enter' && !composing(event) && view.current?.pressEnter()) {
      event.preventDefault();
      view.current.focus();
    }
    return true;
  }

  const retry = () => {
    // The button goes while the retry runs: the bar keeps the keyboard.
    said.current?.focus();
    void view.current?.attach();
  };

  const toNewest = () => {
    said.current?.scrollTo({ top: 0 });
    said.current?.focus();
    setUnseen(false);
  };

  return (
    <main className="app">
      <div ref={screen} className="screen">
        <div ref={host} className="terminal" />
      </div>
      <footer
        className="status"
        onFocus={(event) => {
          lastInBar.current = event.target;
        }}
        onBlur={(event) => {
          // A part that goes loses the keyboard too, and is gone by the time this runs; one
          // the keyboard left is still there (finding 263).
          const left = event.target;
          queueMicrotask(() => {
            // Unless it has the keyboard again by then (round 25, finding 273).
            if (
              left.isConnected &&
              lastInBar.current === left &&
              document.activeElement !== left
            ) {
              lastInBar.current = null;
            }
          });
        }}
        onKeyDown={(event) => {
          // A key the input method has does nothing here, as before the task that moves the
          // keyboard here (`keyBeforeTask`; round 26, finding 284).
          if (composing(event.nativeEvent)) return;
          if (event.key === 'Escape') {
            event.preventDefault();
            view.current?.focus();
          } else if (
            // What the notice of the end says Enter does, Enter does here too (finding 256).
            event.key === 'Enter' &&
            event.target === said.current &&
            view.current?.pressEnter()
          ) {
            event.preventDefault();
            view.current.focus();
          }
        }}
      >
        <div
          ref={said}
          className="said"
          tabIndex={0}
          aria-label="티모 안내. Esc를 누르면 터미널로 돌아갑니다."
          aria-keyshortcuts="Control+Shift+N"
          onScroll={(event) => {
            if (event.currentTarget.scrollTop === 0) setUnseen(false);
          }}
        >
          {problem && (
            <div className="problem" role="alert">
              <p>{problem}</p>
              {retrying ? (
                <p className="retrying">다시 연결하는 중입니다.</p>
              ) : (
                <button type="button" onClick={retry} autoFocus>
                  다시 시도
                </button>
              )}
            </div>
          )}
          <ul className="notices" aria-live="polite">
            {notices.map((text, i) => <li key={i}>{text}</li>).reverse()}
          </ul>
        </div>
        {unseen && (
          <button type="button" className="newest" onClick={toNewest}>
            새 안내 보기 ↑
          </button>
        )}
      </footer>
    </main>
  );
}
