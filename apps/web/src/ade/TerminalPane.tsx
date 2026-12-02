import { useEffect, useRef, useState, type FormEvent } from 'react';
import {
  buildAdeWebSocketUrl,
  buildAdeWsSubprotocol,
  type AdeClientConfig,
  type AdeExecutorPreset,
  type AdeTerminalSummary,
} from '../adeApi';

type Props = {
  cfg: AdeClientConfig;
  selectedRepoKey: string;
  selectedWorktreePath: string;
  terminals: AdeTerminalSummary[];
  activeTerminalId: string;
  onSelectTerminal: (id: string) => void;
  onStartTerminal: (executor: AdeExecutorPreset) => Promise<void>;
  onSendInput: (id: string, data: string) => Promise<void>;
  onCloseTerminal: (id: string) => Promise<void>;
  onTerminalExit: () => void;
  busy: boolean;
};

const MAX_OUTPUT_CHARS = 120_000;

/**
 * Middle column of the ADE workspace: multi-tab local AI / shell terminals streamed over 127.0.0.1 WebSocket
 * with RFC 6455 subprotocol authentication (no token in URL query).
 */
export function TerminalPane({
  cfg,
  selectedRepoKey,
  selectedWorktreePath,
  terminals,
  activeTerminalId,
  onSelectTerminal,
  onStartTerminal,
  onSendInput,
  onCloseTerminal,
  onTerminalExit,
  busy,
}: Props) {
  const [executor, setExecutor] = useState<AdeExecutorPreset>('claude');
  const [outputs, setOutputs] = useState<Record<string, string>>({});
  const [wsState, setWsState] = useState<'idle' | 'connecting' | 'open' | 'closed'>('idle');
  const [line, setLine] = useState('');
  const [starting, setStarting] = useState(false);
  const wsRef = useRef<WebSocket | null>(null);
  const outRef = useRef<HTMLPreElement>(null);
  const onExitRef = useRef(onTerminalExit);
  onExitRef.current = onTerminalExit;

  const active = terminals.find((t) => t.id === activeTerminalId) ?? null;
  const activeOutput = active ? (outputs[active.id] ?? '') : '';

  useEffect(() => {
    if (outRef.current) {
      outRef.current.scrollTop = outRef.current.scrollHeight;
    }
  }, [activeOutput]);

  useEffect(() => {
    if (!active || typeof WebSocket === 'undefined') {
      setWsState('idle');
      return;
    }
    let alive = true;
    let socket: WebSocket;
    try {
      const url = buildAdeWebSocketUrl(cfg.baseUrl, active.id);
      const subproto = buildAdeWsSubprotocol(cfg.token);
      setWsState('connecting');
      socket = new WebSocket(url, [subproto]);
      socket.binaryType = 'arraybuffer';
    } catch {
      setWsState('closed');
      return;
    }
    wsRef.current = socket;
    const decoder = new TextDecoder('utf-8');

    socket.onopen = () => {
      if (alive) setWsState('open');
    };
    socket.onmessage = (ev) => {
      if (!alive) return;
      let chunk = '';
      if (ev.data instanceof ArrayBuffer) {
        chunk = decoder.decode(new Uint8Array(ev.data), { stream: true });
      } else if (typeof ev.data === 'string') {
        chunk = ev.data;
      } else {
        return;
      }
      if (!chunk) return;
      setOutputs((prev) => {
        const next = (prev[active.id] ?? '') + chunk;
        const clipped = next.length > MAX_OUTPUT_CHARS ? next.slice(next.length - MAX_OUTPUT_CHARS) : next;
        return { ...prev, [active.id]: clipped };
      });
    };
    socket.onclose = () => {
      if (alive) {
        setWsState('closed');
        onExitRef.current();
      }
    };
    socket.onerror = () => {
      if (alive) setWsState('closed');
    };

    return () => {
      alive = false;
      wsRef.current = null;
      socket.close();
    };
  }, [active?.id, cfg.baseUrl, cfg.token]);

  async function handleStart() {
    if (!selectedRepoKey || !selectedWorktreePath) return;
    setStarting(true);
    try {
      await onStartTerminal(executor);
    } finally {
      setStarting(false);
    }
  }

  async function handleSend(e: FormEvent) {
    e.preventDefault();
    if (!active) return;
    const payload = `${line}\r`;
    setLine('');
    if (wsRef.current && wsRef.current.readyState === WebSocket.OPEN) {
      wsRef.current.send(payload);
      return;
    }
    await onSendInput(active.id, payload);
  }

  async function handleInterrupt() {
    if (!active) return;
    if (wsRef.current && wsRef.current.readyState === WebSocket.OPEN) {
      wsRef.current.send('\x03');
      return;
    }
    await onSendInput(active.id, '\x03');
  }

  return (
    <section className="ade-pane" aria-label="AI 터미널">
      <div className="ade-pane-head">
        <h2>터미널</h2>
        <div className="ade-status-row">
          <select
            aria-label="실행기 종류"
            value={executor}
            onChange={(e) => setExecutor(e.target.value as AdeExecutorPreset)}
          >
            <option value="claude">claude</option>
            <option value="codex">codex</option>
            <option value="shell">shell</option>
          </select>
          <button
            type="button"
            className="btn primary sm"
            disabled={starting || busy || !selectedRepoKey || !selectedWorktreePath}
            onClick={() => void handleStart()}
          >
            {starting ? '여는 중...' : '새 탭 열기'}
          </button>
        </div>
      </div>

      <div className="ade-tabs" role="tablist" aria-label="열린 터미널 탭">
        {terminals.length === 0 ? (
          <span className="ade-sub">열린 터미널 탭이 없다. 왼쪽에서 Worktree를 고르고 「새 탭 열기」를 누른다.</span>
        ) : (
          terminals.map((t) => (
            <button
              key={t.id}
              type="button"
              role="tab"
              aria-selected={t.id === activeTerminalId}
              className={t.id === activeTerminalId ? 'ade-tab is-active' : 'ade-tab'}
              onClick={() => onSelectTerminal(t.id)}
            >
              <span>{t.title}</span>
              <span>{t.running ? '실행 중' : '종료됨'}</span>
            </button>
          ))
        )}
      </div>

      {active ? (
        <>
          <div className="ade-term-meta">
            <span>
              세션 ID <code>{active.ade_session_id}</code> ·{' '}
              {wsState === 'open' ? '스트림 연결됨' : wsState === 'connecting' ? '스트림 연결 중' : '스트림 대기'}
            </span>
            <div className="ade-status-row">
              <a href="#sessions">세션 현황</a>
              <a href="#inbox">나를 기다리는 것</a>
              <button type="button" className="btn sm" onClick={() => void handleInterrupt()} disabled={!active.running}>
                Ctrl+C
              </button>
              <button type="button" className="btn sm" onClick={() => void onCloseTerminal(active.id)}>
                탭 닫기
              </button>
            </div>
          </div>

          <pre ref={outRef} className="ade-term-output" aria-live="off" tabIndex={0}>
            {activeOutput || '출력을 기다리는 중...'}
          </pre>

          <form className="ade-term-input" onSubmit={(e) => void handleSend(e)}>
            <input
              value={line}
              onChange={(e) => setLine(e.target.value)}
              placeholder="명령이나 응답을 쓰고 Enter로 전송한다 (터미널에서 먼저 답하면 #inbox 릴레이도 닫힌다)"
              aria-label="터미널 입력"
              disabled={!active.running}
              autoComplete="off"
              spellCheck={false}
            />
            <button type="submit" className="btn primary sm" disabled={!active.running}>
              보내기
            </button>
          </form>
        </>
      ) : (
        <div className="ade-pane-body">
          <p className="ade-sub">
            내장 ADE 터미널은 로컬 Go 에이전트의 PTY(Windows ConPTY / Unix PTY)로 직접 실행되며,
            <code>ZM_BATON_ADE_SESSION_ID</code>를 주입해 전역 훅과 중복 보고하지 않는다.
          </p>
        </div>
      )}
    </section>
  );
}
