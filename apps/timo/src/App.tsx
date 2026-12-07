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
  /** The input method gave up a syllable that xterm.js has yet to send. */
  const sending = useRef(false);
  /** The last part of the bar that had the keyboard. */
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
    // A key pressed while a syllable was composed acts once the input method gave it up.
    // xterm.js sends that syllable in a task it asked for first (its own listener came first).
    const composed = () => {
      sending.current = true;
      setTimeout(() => (sending.current = false), 0);
      const key = pending.current;
      pending.current = null;
      if (key !== null) later(key);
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
  // page, where no key reached the terminal (round 23 of the PR #64 review, finding 254).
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
      return;
    }
    const to = moved(key, screen.current!)!;
    screen.current!.scrollTo({ left: to[0], top: to[1] });
  }

  /**
   * Acts once xterm.js sent the syllable the input method gave up: it does so in a task of its
   * own, and empties its input once it loses the keyboard. Moved at once, the keyboard took that
   * syllable with it (round 23 of the PR #64 review, finding 251). Only then: the browser
   * handles keys before such a task, so a key pressed right after would reach the terminal.
   */
  function later(key: WindowKey): void {
    setTimeout(() => act(key), 0);
  }

  /** A key of the window's own, taken before the terminal, or false to leave it to it. */
  function takeKey(event: KeyboardEvent): boolean {
    const key = windowKey(event);
    // A later key: what waited for the input method is dropped.
    if (event.type === 'keydown') pending.current = null;
    if (key === null || !acts(key)) return false;
    if (composing(event)) {
      // The input method has the key: it gives up its syllable, and the key acts then. Not
      // prevented, so that it can.
      if (event.type === 'keydown') pending.current = key;
      return true;
    }
    if (event.type === 'keydown') {
      if (key === 'notices' && sending.current) later(key);
      else act(key);
    }
    event.preventDefault();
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
        onKeyDown={(event) => {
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
