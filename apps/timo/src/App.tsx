import { useEffect, useLayoutEffect, useRef, useState } from 'react';

import { TerminalView } from './terminal';

/**
 * One window, one terminal (zm-docs DEC-0289). Under the terminal, a bar of a fixed height says
 * what Timo has to say: a problem of the connection with a retry, then Timo's notices, the
 * newest first; what does not fit scrolls. The bar never covers the terminal, so the last
 * screen can be read and selected while a problem is shown, and never changes the terminal's
 * size (round 20 of the PR #64 review, findings 225 and 230). A terminal larger than the window
 * scrolls (round 21, finding 234). While earlier notices are read, a button says that a newer one
 * came, and goes to it (finding 239).
 */
export function App() {
  const host = useRef<HTMLDivElement>(null);
  const said = useRef<HTMLDivElement>(null);
  const view = useRef<TerminalView | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [notices, setNotices] = useState<readonly string[]>([]);
  const [unseen, setUnseen] = useState(false);

  useEffect(() => {
    const terminal = new TerminalView(host.current!, { onProblem: setProblem, onNotices: setNotices });
    view.current = terminal;
    void terminal.attach();
    return () => terminal.dispose();
  }, []);

  // Something new is said at the top of the bar while it is scrolled down.
  useLayoutEffect(() => {
    const bar = said.current;
    setUnseen(bar !== null && bar.scrollTop > 0 && (problem !== null || notices.length > 0));
  }, [problem, notices]);

  const retry = () => {
    setProblem(null);
    void view.current?.attach();
  };

  const toNewest = () => {
    said.current?.scrollTo({ top: 0 });
    setUnseen(false);
  };

  return (
    <main className="app">
      <div className="screen">
        <div ref={host} className="terminal" />
      </div>
      <footer className="status">
        <div
          ref={said}
          className="said"
          onScroll={(event) => {
            if (event.currentTarget.scrollTop === 0) setUnseen(false);
          }}
        >
          {problem && (
            <div className="problem" role="alert">
              <p>{problem}</p>
              <button type="button" onClick={retry} autoFocus>
                다시 시도
              </button>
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
