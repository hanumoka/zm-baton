import { useCallback, useEffect, useState } from 'react';
import {
  chatApi,
  type BotTurnMode,
  type ChatChannelView,
  type ChatMessageView,
  type DurableExecutionView,
} from '../chatApi';
import { ChatComposer } from './ChatComposer';
import { ChatMessages } from './ChatMessages';

export function Chat({
  onError,
  onRead,
}: {
  onError: (e: unknown) => void;
  onRead: () => void;
}) {
  const [channel, setChannel] = useState<ChatChannelView | null>(null);
  const [messages, setMessages] = useState<ChatMessageView[]>([]);
  const [executions, setExecutions] = useState<DurableExecutionView[]>([]);
  const [busy, setBusy] = useState(false);
  const [busyExecId, setBusyExecId] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);

  const loadAll = useCallback(async () => {
    try {
      const ch = await chatApi.ensureSoloChannel();
      const [msgs, execs] = await Promise.all([chatApi.listMessages(ch.id), chatApi.listExecutions(15)]);
      setChannel(ch);
      setMessages(msgs);
      setExecutions(execs);
      onRead();
    } catch (e) {
      onError(e);
    }
  }, [onError, onRead]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  async function handleSend(payload: { body: string; mode: BotTurnMode; draft_title?: string }) {
    if (!channel) return;
    setBusy(true);
    setNote(null);
    try {
      const res = await chatApi.runTurn(channel.id, payload);
      setNote(res.deduplicated ? '중복 요청으로 기존 실행 결과를 재사용했다.' : null);
      await loadAll();
    } catch (e) {
      onError(e);
    } finally {
      setBusy(false);
    }
  }

  async function handleRollover() {
    if (!channel) return;
    setBusy(true);
    try {
      const next = await chatApi.rollover(channel.id);
      setNote(`세션을 무재기동 이월했다 (${next.id.slice(0, 12)}).`);
      await loadAll();
    } catch (e) {
      onError(e);
    } finally {
      setBusy(false);
    }
  }

  async function handleDecide(executionId: string, decision: 'approved' | 'rejected') {
    setBusyExecId(executionId);
    setNote(null);
    try {
      const reason = decision === 'rejected' ? '대화 화면에서 사람이 거절했다' : '대화 화면에서 사람이 승인했다';
      await chatApi.decideExecution(executionId, decision, reason);
      setNote(decision === 'approved' ? '제안을 승인하고 대기함을 닫았다.' : '제안을 거절하고 대기함을 닫았다.');
      await loadAll();
    } catch (e) {
      onError(e);
    } finally {
      setBusyExecId(null);
    }
  }

  return (
    <section className="chat-screen" aria-label="공용 마스터 봇">
      <header className="chat-head">
        <div>
          <h2>{channel?.name ?? '공용 마스터 봇'}</h2>
          <p className="chat-sub">
            매 턴 DB 공유 원장 기준으로 문맥을 새로 조립한다(DEC-0050: 비공개 개인 메모 제외). 승인 제안은 「나를 기다리는 것」과 함께 연결된다.
          </p>
        </div>
        <div className="chat-meta">
          {channel?.active_session && (
            <>
              <span className="chat-badge" data-tone="neutral">세션 {channel.active_session.id.slice(0, 12)}</span>
              <span className="chat-badge" data-tone="neutral">{channel.active_session.turn_count}턴</span>
              <span className="chat-badge" data-tone="neutral">약 {channel.active_session.token_estimate}토큰</span>
            </>
          )}
          <button type="button" className="btn" disabled={busy || !channel} onClick={() => void handleRollover()}>
            세션 이월
          </button>
        </div>
      </header>

      {note && <p className="chat-sub" role="status">{note}</p>}

      <div className="chat-layout">
        <div className="chat-screen">
          <ChatMessages messages={messages} busyExecId={busyExecId} onDecide={(id, dec) => void handleDecide(id, dec)} />
          <ChatComposer busy={busy} onSubmit={handleSend} />
        </div>
        <aside className="chat-aside" aria-label="최근 봇 실행 상태">
          <h3>최근 내구성 실행 (서버 봇 전용)</h3>
          {executions.length === 0 ? (
            <p className="chat-sub">실행 기록이 없다.</p>
          ) : (
            <ul className="chat-exec-list">
              {executions.slice(0, 8).map((ex) => (
                <li key={ex.id} className="chat-exec-item">
                  <span>
                    <strong className="num">{ex.id.slice(0, 12)}</strong> · {ex.state}
                  </span>
                  <span>
                    시도 {ex.attempt_count}/{ex.max_attempts} · {ex.execution_kind}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </aside>
      </div>
    </section>
  );
}
