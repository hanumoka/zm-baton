import { useState, type FormEvent } from 'react';
import type { BotTurnMode } from '../chatApi';

const MODE_LABELS: { id: BotTurnMode; label: string }[] = [
  { id: 'chat', label: '일반 대화' },
  { id: 'draft_work', label: '작업 초안 만들기' },
  { id: 'propose_approval', label: '승인 요청 올리기' },
];

export function ChatComposer({
  busy,
  onSubmit,
}: {
  busy: boolean;
  onSubmit: (payload: { body: string; mode: BotTurnMode; draft_title?: string }) => Promise<void>;
}) {
  const [mode, setMode] = useState<BotTurnMode>('chat');
  const [draftTitle, setDraftTitle] = useState('');
  const [body, setBody] = useState('');

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    const clean = body.trim();
    if (!clean || busy) return;
    await onSubmit({
      body: clean,
      mode,
      draft_title: draftTitle.trim() || undefined,
    });
    setBody('');
    setDraftTitle('');
  }

  return (
    <form className="chat-composer" onSubmit={(e) => void handleSubmit(e)}>
      <div className="chat-mode-row" role="radiogroup" aria-label="대화 실행 방식">
        {MODE_LABELS.map((item) => (
          <button
            key={item.id}
            type="button"
            className={mode === item.id ? 'btn btn-primary' : 'btn'}
            aria-pressed={mode === item.id}
            onClick={() => setMode(item.id)}
          >
            {item.label}
          </button>
        ))}
      </div>
      {mode !== 'chat' && (
        <input
          type="text"
          value={draftTitle}
          onChange={(e) => setDraftTitle(e.target.value)}
          placeholder={mode === 'draft_work' ? '작업 초안 제목 (선택)' : '승인 요청 제목 (선택)'}
          aria-label="초안 또는 제안 제목"
        />
      )}
      <textarea
        rows={3}
        value={body}
        onChange={(e) => setBody(e.target.value)}
        placeholder="공용 마스터 봇에게 공유 작업·결정·문서 기준으로 질문하거나 초안을 요청한다 (비공개 개인 메모는 참조하지 않음)"
        aria-label="공용 봇 메시지 입력"
      />
      <div className="chat-card-actions">
        <button type="submit" className="btn btn-primary" disabled={busy || body.trim() === ''}>
          {busy ? '실행 중...' : '보내기'}
        </button>
      </div>
    </form>
  );
}
