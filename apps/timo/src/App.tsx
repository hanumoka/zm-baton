import { useEffect, useRef, useState } from 'react';

import { TerminalView } from './terminal';

/**
 * One window, one terminal (zm-docs DEC-0289). Under the terminal, a bar of a fixed height says
 * what Timo has to say: a problem of the connection with a retry, then Timo's notices, the
 * newest first; what does not fit scrolls. The bar never covers the terminal, so the last
 * screen can be read and selected while a problem is shown, and never changes the terminal's
 * size (round 20 of the PR #64 review, findings 225 and 230).
 */
export function App() {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<TerminalView | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [notices, setNotices] = useState<readonly string[]>([]);

  useEffect(() => {
    const terminal = new TerminalView(host.current!, { onProblem: setProblem, onNotices: setNotices });
    view.current = terminal;
    void terminal.attach();
    return () => terminal.dispose();
  }, []);

  const retry = () => {
    setProblem(null);
    void view.current?.attach();
  };

  return (
    <main className="app">
      <div className="screen">
        <div ref={host} className="terminal" />
      </div>
      <footer className="status">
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
      </footer>
    </main>
  );
}
