import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import type { ChatMessageView } from './chatApi';
import { Chat } from './chat/Chat';
import { ChatComposer } from './chat/ChatComposer';
import { ChatMessages } from './chat/ChatMessages';

describe('chat screen (Slice 3 shared master bot)', () => {
  it('renders the 1-channel shared master bot header and DEC-0050 policy notice', () => {
    const html = renderToStaticMarkup(<Chat onError={() => {}} onRead={() => {}} />);
    expect(html).toContain('공용 마스터 봇');
    expect(html).toContain('DEC-0050');
    expect(html).toContain('세션 이월');
    expect(html).toContain('최근 내구성 실행');
  });

  it('renders tool pointers, linked work item card, inline approval card, and approval badge', () => {
    const messages: ChatMessageView[] = [
      {
        id: 'msg_019a0000-0000-7000-8000-000000000001',
        channel_id: 'chn_1',
        thread_root_id: null,
        sender_kind: 'bot',
        sender_id: 'bot_1',
        body: '공유 작업 요약 및 초안 생성 완료',
        tool_pointers: [{ ref: 'ptr_a1b2c3d4e5f6', kind: 'tool_output', summary: 'diff...', byte_length: 480 }],
        linked_work_item_id: 'wrk_019a0000-0000-7000-8000-000000000002',
        linked_approval_id: null,
        linked_execution_id: 'dex_019a0000-0000-7000-8000-000000000003',
        linked_execution_state: 'waiting_approval',
        bot_session_id: 'bsn_1',
        created_at: '2026-12-02T04:00:00Z',
      },
      {
        id: 'msg_019a0000-0000-7000-8000-000000000004',
        channel_id: 'chn_1',
        thread_root_id: null,
        sender_kind: 'bot',
        sender_id: 'bot_approval',
        body: '사람 승인 판정 완료: 승인',
        tool_pointers: [],
        linked_work_item_id: null,
        linked_approval_id: 'apv_019a0000-0000-7000-8000-000000000005',
        linked_execution_id: 'dex_019a0000-0000-7000-8000-000000000003',
        linked_execution_state: 'succeeded',
        bot_session_id: 'bsn_1',
        created_at: '2026-12-02T04:01:00Z',
      },
    ];
    const html = renderToStaticMarkup(<ChatMessages messages={messages} busyExecId={null} onDecide={() => {}} />);
    expect(html).toContain('ptr_a1b2c3d4e5f6');
    expect(html).toContain('480B');
    expect(html).toContain('#work?item=wrk_019a0000-0000-7000-8000-000000000002');
    expect(html).toContain('승인 대기');
    expect(html).toContain('apv_019a0000-0000-7000-8000-000000000005');
  });

  it('renders composer modes for chat, draft work, and approval proposal', () => {
    const html = renderToStaticMarkup(<ChatComposer busy={false} onSubmit={async () => {}} />);
    expect(html).toContain('일반 대화');
    expect(html).toContain('작업 초안 만들기');
    expect(html).toContain('승인 요청 올리기');
  });
});
