import { useEffect, useLayoutEffect, useRef, useState } from 'react';

import { moved, windowKey } from './keys';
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
export function App() {
  const host = useRef<HTMLDivElement>(null);
  const screen = useRef<HTMLDivElement>(null);
  const said = useRef<HTMLDivElement>(null);
  const view = useRef<TerminalView | null>(null);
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
    return () => terminal.dispose();
  }, []);

  // Something new is said at the top of the bar while it is scrolled down.
  useLayoutEffect(() => {
    const bar = said.current;
    setUnseen(bar !== null && bar.scrollTop > 0 && (problem !== null || notices.length > 0));
  }, [problem, notices]);

  /** A key of the window's own, taken before the terminal, or false to leave it to it. */
  function takeKey(event: KeyboardEvent): boolean {
    const key = windowKey(event);
    if (key === null) return false;
    if (key === 'notices') {
      // Nothing to go to while the bar says nothing.
      if (!said.current?.textContent) return false;
      if (event.type === 'keydown') said.current.focus();
    } else {
      const box = screen.current;
      const to = box && moved(key, box);
      if (!to) return false;
      if (event.type === 'keydown') box.scrollTo({ left: to[0], top: to[1] });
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
        onKeyDown={(event) => {
          if (event.key !== 'Escape') return;
          event.preventDefault();
          view.current?.focus();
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
