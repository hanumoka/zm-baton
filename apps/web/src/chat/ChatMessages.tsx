import type { ChatMessageView } from '../chatApi';

const SENDER_LABEL: Record<ChatMessageView['sender_kind'], string> = {
  person: '나',
  bot: '공용 마스터 봇',
  ade: '로컬 ADE',
};

const EXEC_STATE_LABEL: Record<string, string> = {
  waiting_approval: '승인 대기',
  succeeded: '승인·완료',
  failed: '거절·실패',
  running: '실행 중',
  queued: '대기 중',
};

export function ChatMessages({
  messages,
  busyExecId,
  onDecide,
}: {
  messages: ChatMessageView[];
  busyExecId: string | null;
  onDecide: (executionId: string, decision: 'approved' | 'rejected') => void;
}) {
  if (messages.length === 0) {
    return (
      <p className="chat-sub">
        아직 대화 기록이 없다. 아래에서 공유 작업 요약, 작업 초안 만들기, 또는 승인 요청 카드를 바로 시작할 수 있다.
      </p>
    );
  }

  return (
    <ul className="chat-feed" aria-label="공용 봇 대화 기록">
      {messages.map((m) => (
        <li key={m.id} className="chat-msg" data-sender={m.sender_kind}>
          <div className="chat-msg-head">
            <span>
              <strong>{SENDER_LABEL[m.sender_kind]}</strong> · <span className="num">{m.id.slice(0, 12)}</span>
            </span>
            <time className="num">{m.created_at.slice(0, 19).replace('T', ' ')}</time>
          </div>
          <p className="chat-msg-body">{m.body}</p>
          {m.tool_pointers.length > 0 && (
            <div className="chat-pointers">
              {m.tool_pointers.map((p) => (
                <span key={p.ref} className="chat-badge" data-tone="neutral">
                  포인터 {p.ref} ({p.byte_length}B)
                </span>
              ))}
            </div>
          )}
          {m.linked_work_item_id && (
            <div className="chat-card">
              <span>
                연결된 작업 초안: <strong className="num">{m.linked_work_item_id}</strong>
              </span>
              <a className="btn" href={`#work?item=${encodeURIComponent(m.linked_work_item_id)}`}>
                작업 열기
              </a>
            </div>
          )}
          {m.linked_execution_id && m.linked_execution_state === 'waiting_approval' && (
            <div className="chat-card">
              <span>
                승인 카드 <strong className="num">{m.linked_execution_id}</strong> ·{' '}
                <span className="chat-badge" data-tone="warn">
                  {EXEC_STATE_LABEL[m.linked_execution_state] ?? m.linked_execution_state}
                </span>
              </span>
              <div className="chat-card-actions">
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={busyExecId === m.linked_execution_id}
                  onClick={() => onDecide(m.linked_execution_id!, 'approved')}
                >
                  승인
                </button>
                <button
                  type="button"
                  className="btn"
                  disabled={busyExecId === m.linked_execution_id}
                  onClick={() => onDecide(m.linked_execution_id!, 'rejected')}
                >
                  거절
                </button>
              </div>
            </div>
          )}
          {m.linked_approval_id && (
            <div className="chat-card">
              <span>
                사람 승인 기록: <strong className="num">{m.linked_approval_id}</strong>
              </span>
              <span className="chat-badge" data-tone="ok">
                기록 완료
              </span>
            </div>
          )}
        </li>
      ))}
    </ul>
  );
}
