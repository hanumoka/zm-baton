import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import { confirmProblem, screenForHomeViewPref, type ExplanationCard } from './explanationApi';
import { Inbox } from './inbox/Inbox';
import { HomeViewSection } from './me/HomeViewSection';
import { ExplanationCardPanel } from './review/ExplanationCardPanel';

const sampleCard = (over: Partial<ExplanationCard> = {}): ExplanationCard => ({
  id: 'exp_1',
  org_id: 'org_owner',
  project_id: null,
  work_item_id: 'wrk_1',
  run_id: 'run_1',
  agent_session_id: null,
  review_item_id: 'rvw_1',
  revision: 1,
  risk_tier: 'critical_hotspot',
  intent_summary: '1. 보안 경계 수정 요약\n2. 영향 파일 확인',
  logical_cohorts: [{ order: 1, title: '인증 경계', rationale: '토큰 검증 경로 변경', files: ['apps/server/auth/Auth.kt'] }],
  mermaid_diagram: 'flowchart LR\n  A["인증"] --> C1["검증"]',
  audience_views: { developer: '개발자 요약', non_developer: '비개발자 요약' },
  source_ref: '0123456789ab',
  created_by: 'usr_owner',
  created_at: '2026-12-02T00:00:00Z',
  updated_at: '2026-12-02T00:00:00Z',
  my_check: null,
  ...over,
});

describe('ExplanationCard and 2-tier understanding check (DEC-0248)', () => {
  it('enforces >= 5 trimmed characters only for critical_hotspot and allows 1-click for standard', () => {
    expect(confirmProblem('standard', '')).toBeNull();
    expect(confirmProblem('critical_hotspot', '')).not.toBeNull();
    expect(confirmProblem('critical_hotspot', '  1234  ')).not.toBeNull();
    expect(confirmProblem('critical_hotspot', '권한 경계 확인함')).toBeNull();
  });

  it('renders critical_hotspot card with cohorts, diagram, disabled button until 5 chars, and fallback when missing', () => {
    const html = renderToStaticMarkup(<ExplanationCardPanel reviewId="rvw_1" initialCard={sampleCard()} />);
    expect(html).toContain('핵심 변경 · 5자 이상 확인 메모 필요');
    expect(html).toContain('인증 경계');
    expect(html).toContain('flowchart LR');
    expect(html).toContain('핵심 이해 확인 기록');
    expect(html).toContain('disabled=""');

    const stdHtml = renderToStaticMarkup(<ExplanationCardPanel reviewId="rvw_1" initialCard={sampleCard({ risk_tier: 'standard' })} />);
    expect(stdHtml).toContain('1클릭 이해 확인');
    expect(stdHtml).not.toContain('disabled=""');

    const missingHtml = renderToStaticMarkup(<ExplanationCardPanel reviewId="rvw_1" initialCard={null} />);
    expect(missingHtml).toContain('수동 diff를 바로 보거나 해설 카드를 만들 수 있다');
    expect(missingHtml).toContain('해설 카드 만들기');
  });
});

describe('Option D start screen and aggregate debt strip (DEC-0246, DEC-0092 §4)', () => {
  it('maps home_view_pref values to B/A/C screens with B (inbox) as default', () => {
    expect(screenForHomeViewPref(undefined)).toBe('inbox');
    expect(screenForHomeViewPref('inbox_debt')).toBe('inbox');
    expect(screenForHomeViewPref('chat_bot')).toBe('chat');
    expect(screenForHomeViewPref('project_wiki')).toBe('documents');
  });

  it('renders Option D selector and self-only understanding check notice in #me', () => {
    const html = renderToStaticMarkup(
      <HomeViewSection
        currentPref="chat_bot"
        initialChecks={[
          {
            id: 'uch_1',
            explanation_card_id: 'exp_1',
            risk_tier: 'critical_hotspot',
            confirm_note: '본인 전용 확인 메모',
            confirmed_revision: 1,
            confirmed_at: '2026-12-02T00:00:00Z',
          },
        ]}
      />,
    );
    expect(html).toContain('시작 화면');
    expect(html).toContain('공용 봇 대화');
    expect(html).toContain('확인 메모는 본인만 볼 수 있습니다');
    expect(html).toContain('본인 전용 확인 메모');
  });

  it('shows aggregate 3-fold open debt counts in Inbox without any per-person metrics', () => {
    const html = renderToStaticMarkup(
      <Inbox
        items={[]}
        error={null}
        sessions={[]}
        now={Date.parse('2026-12-02T00:00:00Z')}
        onChanged={() => {}}
        onError={() => {}}
        onReload={() => {}}
        debtSummary={{ open_total: 4, open_cognitive: 2, open_technical: 1, open_intent: 1, open_critical: 1, resolved_total: 3 }}
      />,
    );
    expect(html).toContain('열린 부채');
    expect(html).toContain('인지');
    expect(html).toContain('기술');
    expect(html).toContain('의도');
  });
});
