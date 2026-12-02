import { call } from './workApi';
import type { MeView } from './sessionsApi';
import type { ScreenId } from './shell/screens';

export type HomeViewPref = 'inbox_debt' | 'chat_bot' | 'project_wiki';

export const HOME_VIEW_OPTIONS: { value: HomeViewPref; label: string; description: string; screen: ScreenId }[] = [
  {
    value: 'inbox_debt',
    label: '대기함 (기본)',
    description: '승인·권한 요청·충돌·위험 검토와 3중 부채 요약을 첫 화면으로 연다.',
    screen: 'inbox',
  },
  {
    value: 'chat_bot',
    label: '공용 봇 대화',
    description: '상시 공용 마스터 봇 대화 화면으로 바로 시작한다.',
    screen: 'chat',
  },
  {
    value: 'project_wiki',
    label: '프로젝트 문서',
    description: '문서·위키 정본 목록 화면으로 바로 시작한다.',
    screen: 'documents',
  },
];

export function screenForHomeViewPref(pref: HomeViewPref | string | null | undefined): ScreenId {
  return HOME_VIEW_OPTIONS.find((o) => o.value === pref)?.screen ?? 'inbox';
}

export type LogicalCohort = {
  order: number;
  title: string;
  rationale: string;
  files: string[];
};

export type UnderstandingCheck = {
  id: string;
  explanation_card_id: string;
  risk_tier: 'standard' | 'critical_hotspot';
  confirm_note: string | null;
  confirmed_revision: number;
  confirmed_at: string;
};

export type ExplanationCard = {
  id: string;
  org_id: string;
  project_id: string | null;
  work_item_id: string | null;
  run_id: string | null;
  agent_session_id: string | null;
  review_item_id: string | null;
  revision: number;
  risk_tier: 'standard' | 'critical_hotspot';
  intent_summary: string;
  logical_cohorts: LogicalCohort[];
  mermaid_diagram: string | null;
  audience_views: Record<string, string>;
  source_ref: string | null;
  created_by: string;
  created_at: string;
  updated_at: string;
  /** Strictly the requesting person's own check for the current revision (DEC-0092 §4). */
  my_check: UnderstandingCheck | null;
};

export type ConfirmUnderstandingOut = {
  check: UnderstandingCheck;
  card: ExplanationCard;
  resolved_debt_count: number;
};

export type DebtSummary = {
  open_total: number;
  open_cognitive: number;
  open_technical: number;
  open_intent: number;
  open_critical: number;
  resolved_total: number;
};

export type DebtLedgerItem = {
  id: string;
  project_id: string | null;
  debt_kind: 'cognitive' | 'technical' | 'intent';
  severity: 'low' | 'medium' | 'high' | 'critical';
  title: string;
  summary: string | null;
  source_kind: string;
  source_id: string;
  churn_complexity_score: number;
  status: 'open' | 'resolved' | 'waived';
  created_at: string;
  updated_at: string;
};

export const CRITICAL_NOTE_MIN = 5;

export function confirmProblem(riskTier: 'standard' | 'critical_hotspot', note: string): string | null {
  if (riskTier === 'critical_hotspot' && Array.from(note.trim()).length < CRITICAL_NOTE_MIN) {
    return `핵심 변경은 ${CRITICAL_NOTE_MIN}자 이상 확인 메모를 적어야 완료된다`;
  }
  return null;
}

const enc = encodeURIComponent;

export const explanationApi = {
  byReview: (reviewId: string, signal?: AbortSignal) =>
    call<ExplanationCard>('GET', `/api/v1/explanations/by-review/${enc(reviewId)}`, undefined, signal),
  create: (body: { review_item_id?: string; work_item_id?: string; risk_tier?: 'standard' | 'critical_hotspot'; intent_summary?: string }) =>
    call<ExplanationCard>('POST', '/api/v1/explanations', body),
  confirm: (cardId: string, body: { confirm_note?: string; confirmed_revision?: number }) =>
    call<ConfirmUnderstandingOut>('POST', `/api/v1/explanations/${enc(cardId)}/confirm`, body),
  myChecks: (signal?: AbortSignal, limit = 20) =>
    call<UnderstandingCheck[]>('GET', `/api/v1/me/understanding-checks?limit=${limit}`, undefined, signal),
  debtSummary: (signal?: AbortSignal) => call<DebtSummary>('GET', '/api/v1/debt/summary', undefined, signal),
  listDebt: (status?: string, signal?: AbortSignal) =>
    call<DebtLedgerItem[]>('GET', status ? `/api/v1/debt?status=${enc(status)}` : '/api/v1/debt', undefined, signal),
  setHomeViewPref: (home_view_pref: HomeViewPref) => call<MeView>('PUT', '/api/me/home-view', { home_view_pref }),
};
