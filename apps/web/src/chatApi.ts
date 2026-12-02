import { call } from './workApi';

export type BotProfileView = {
  id: string;
  org_id: string;
  scope: 'org' | 'team' | 'personal';
  team_id: string | null;
  owner_user_id: string | null;
  name: string;
  role_kind: string;
  llm_endpoint_id: string | null;
  guardrails: Record<string, unknown>;
  revision: number;
  enabled: boolean;
  can_manage: boolean;
};

export type BotSessionView = {
  id: string;
  bot_profile_id: string;
  channel_id: string;
  parent_session_id: string | null;
  state: 'active' | 'rolled_over';
  turn_count: number;
  token_estimate: number;
  rollover_summary: string | null;
  created_at: string;
  rolled_over_at: string | null;
};

export type ChatChannelView = {
  id: string;
  org_id: string;
  channel_kind: 'solo_bot' | 'team' | 'project';
  project_id: string | null;
  team_id: string | null;
  owner_user_id: string | null;
  name: string;
  active_session: BotSessionView | null;
  bot_profile: BotProfileView | null;
  created_at: string;
  updated_at: string;
};

export type ToolPointerView = {
  ref: string;
  kind: string;
  summary: string;
  byte_length: number;
};

export type ChatMessageView = {
  id: string;
  channel_id: string;
  thread_root_id: string | null;
  sender_kind: 'person' | 'bot' | 'ade';
  sender_id: string;
  body: string;
  tool_pointers: ToolPointerView[];
  linked_work_item_id: string | null;
  linked_approval_id: string | null;
  linked_execution_id: string | null;
  linked_execution_state: string | null;
  bot_session_id: string | null;
  created_at: string;
};

export type DurableExecutionView = {
  id: string;
  org_id: string;
  execution_kind: string;
  idempotency_key: string;
  requested_by_user_id: string;
  channel_id: string | null;
  bot_session_id: string | null;
  state: 'queued' | 'running' | 'waiting_approval' | 'succeeded' | 'failed';
  attempt_count: number;
  max_attempts: number;
  last_error: string | null;
  created_at: string;
  updated_at: string;
  completed_at: string | null;
};

export type BotTurnMode = 'chat' | 'draft_work' | 'propose_approval';

export type BotTurnResponse = {
  deduplicated: boolean;
  execution: DurableExecutionView;
  session: BotSessionView;
  user_message: ChatMessageView | null;
  bot_message: ChatMessageView | null;
  visible_context_counts: Record<string, number>;
};

export type BotApprovalDecisionResponse = {
  approval_id: string;
  decision: string;
  execution: DurableExecutionView;
  confirmation_message: ChatMessageView | null;
};

const enc = encodeURIComponent;

export const chatApi = {
  ensureSoloChannel: () => call<ChatChannelView>('POST', '/api/chat/channels/solo', {}),
  listMessages: (channelId: string, limit = 80) =>
    call<ChatMessageView[]>('GET', `/api/chat/channels/${enc(channelId)}/messages?limit=${limit}`),
  runTurn: (
    channelId: string,
    body: { body: string; mode: BotTurnMode; draft_title?: string; idempotency_key?: string },
  ) => call<BotTurnResponse>('POST', `/api/chat/channels/${enc(channelId)}/turns`, body),
  rollover: (channelId: string, summary?: string) =>
    call<BotSessionView>('POST', `/api/chat/channels/${enc(channelId)}/rollover`, { summary: summary || null }),
  listExecutions: (limit = 20) => call<DurableExecutionView[]>('GET', `/api/bot/executions?limit=${limit}`),
  decideExecution: (executionId: string, decision: 'approved' | 'rejected', note?: string) =>
    call<BotApprovalDecisionResponse>('POST', `/api/bot/executions/${enc(executionId)}/decide`, {
      decision,
      note: note || null,
    }),
};
