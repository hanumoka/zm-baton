import { useEffect, useRef, useState } from 'react';

import { TerminalView } from './terminal';

/** One window, one terminal (zm-docs DEC-0289). Problems show over the terminal with a retry. */
export function App() {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<TerminalView | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    const terminal = new TerminalView(host.current!, { onProblem: setProblem });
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
      <div ref={host} className="terminal" />
      {problem && (
        <div className="problem" role="alert">
          <p>{problem}</p>
          <button type="button" onClick={retry} autoFocus>
            다시 시도
          </button>
        </div>
      )}
    </main>
  );
}
