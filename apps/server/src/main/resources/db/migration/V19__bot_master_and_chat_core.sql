-- V1.0 Slice 3: Always-on shared master bot, 1-channel chat MVP, and PostgreSQL lightweight
-- durable execution state machine (DEC-0247, DEC-0248, DEC-0050, DEC-0185 §3).
--
-- Scope:
-- - `durable_executions` and `outbox_events` are strictly for server bot & outbox work; local ADE
--   runs remain in `runs` and are never re-executed automatically by the central server (DEC-0185 §3).
-- - Extends `approvals.target_kind` and `inbox_items.kind`/`source_kind` CHECK constraints without
--   modifying V1..V18 migrations or existing rows.

create table chat_channels (
	id text primary key,
	org_id text not null references organizations (id),
	project_id text references projects (id),
	team_id text references teams (id),
	owner_user_id text references users (id),
	channel_kind text not null check (channel_kind in ('solo_bot', 'team', 'project')),
	name text not null,
	created_by_user_id text not null references users (id),
	created_at timestamptz not null default now(),
	updated_at timestamptz not null default now(),
	constraint chat_channels_kind_owner_check check (
		(channel_kind = 'solo_bot' and owner_user_id is not null and team_id is null and project_id is null) or
		(channel_kind = 'team' and team_id is not null and owner_user_id is null) or
		(channel_kind = 'project' and project_id is not null and owner_user_id is null)
	)
);

create unique index chat_channels_one_solo_bot
	on chat_channels (org_id, owner_user_id)
	where channel_kind = 'solo_bot';

create index chat_channels_org_idx on chat_channels (org_id, updated_at desc, id desc);

create table bot_profiles (
	id text primary key,
	org_id text not null references organizations (id),
	scope text not null check (scope in ('org', 'team', 'personal')),
	team_id text references teams (id),
	owner_user_id text references users (id),
	name text not null,
	role_kind text not null check (role_kind in ('master', 'wiki_sync', 'explainer', 'ops')),
	llm_endpoint_id text references llm_endpoints (id) on delete set null,
	guardrails_json jsonb not null default '{}'::jsonb,
	revision integer not null default 1 check (revision >= 1),
	enabled boolean not null default true,
	created_by_user_id text not null references users (id),
	created_at timestamptz not null default now(),
	updated_at timestamptz not null default now(),
	constraint bot_profiles_scope_owner_check check (
		(scope = 'org' and team_id is null and owner_user_id is null) or
		(scope = 'team' and team_id is not null and owner_user_id is null) or
		(scope = 'personal' and owner_user_id is not null and team_id is null)
	)
);

create index bot_profiles_org_scope_idx on bot_profiles (org_id, scope, role_kind, enabled);

create table bot_sessions (
	id text primary key,
	org_id text not null references organizations (id),
	bot_profile_id text not null references bot_profiles (id),
	channel_id text not null references chat_channels (id),
	parent_session_id text references bot_sessions (id),
	state text not null default 'active' check (state in ('active', 'rolled_over')),
	turn_count integer not null default 0 check (turn_count >= 0),
	token_estimate integer not null default 0 check (token_estimate >= 0),
	rollover_summary text,
	created_at timestamptz not null default now(),
	updated_at timestamptz not null default now(),
	rolled_over_at timestamptz
);

create unique index bot_sessions_one_active
	on bot_sessions (bot_profile_id, channel_id)
	where state = 'active';

create index bot_sessions_channel_idx on bot_sessions (channel_id, created_at desc, id desc);

create table durable_executions (
	id text primary key,
	org_id text not null references organizations (id),
	execution_kind text not null check (execution_kind in ('bot_turn', 'outbox_dispatch', 'rollover')),
	idempotency_key text not null,
	requested_by_user_id text not null references users (id),
	channel_id text references chat_channels (id),
	bot_session_id text references bot_sessions (id),
	state text not null default 'queued'
		check (state in ('queued', 'running', 'waiting_approval', 'succeeded', 'failed')),
	payload_json jsonb not null default '{}'::jsonb,
	checkpoint_json jsonb not null default '{}'::jsonb,
	result_json jsonb,
	attempt_count integer not null default 0 check (attempt_count >= 0),
	max_attempts integer not null default 3 check (max_attempts between 1 and 10),
	lease_owner text,
	lease_until timestamptz,
	last_error text,
	created_at timestamptz not null default now(),
	updated_at timestamptz not null default now(),
	completed_at timestamptz,
	constraint durable_executions_org_idemp_unique unique (org_id, idempotency_key)
);

create index durable_executions_claim_idx
	on durable_executions (state, lease_until, created_at)
	where state in ('queued', 'running');

create index durable_executions_org_idx on durable_executions (org_id, created_at desc, id desc);

create table outbox_events (
	id text primary key,
	org_id text not null references organizations (id),
	execution_id text references durable_executions (id),
	event_kind text not null,
	payload_json jsonb not null default '{}'::jsonb,
	state text not null default 'pending' check (state in ('pending', 'published', 'failed')),
	attempt_count integer not null default 0 check (attempt_count >= 0),
	last_error text,
	created_at timestamptz not null default now(),
	published_at timestamptz
);

create index outbox_events_pending_idx on outbox_events (state, created_at) where state = 'pending';

create table chat_messages (
	id text primary key,
	org_id text not null references organizations (id),
	channel_id text not null references chat_channels (id),
	thread_root_id text references chat_messages (id),
	sender_kind text not null check (sender_kind in ('person', 'bot', 'ade')),
	sender_id text not null,
	body text not null,
	tool_pointers_json jsonb not null default '[]'::jsonb,
	linked_work_item_id text references work_items (id),
	linked_approval_id text references approvals (id),
	linked_execution_id text references durable_executions (id),
	bot_session_id text references bot_sessions (id),
	created_at timestamptz not null default now()
);

create index chat_messages_channel_idx on chat_messages (channel_id, created_at asc, id asc);

-- Extend approvals.target_kind CHECK constraint (DEC-0248 single source of truth).
alter table approvals drop constraint approvals_target_kind;
alter table approvals add constraint approvals_target_kind
	check (target_kind in (
		'decision', 'document_version', 'review_item',
		'durable_execution', 'understanding_check', 'chat_message'
	));

-- Extend inbox_items.kind and inbox_items.source_kind CHECK constraints safely.
do $$
declare
	r record;
begin
	for r in
		select c.conname
		  from pg_constraint c
		  join pg_class t on t.oid = c.conrelid
		  join pg_namespace n on n.oid = t.relnamespace
		 where n.nspname = current_schema()
		   and t.relname = 'inbox_items'
		   and c.contype = 'c'
		   and (pg_get_constraintdef(c.oid) like '%kind%' or pg_get_constraintdef(c.oid) like '%source_kind%')
		   and pg_get_constraintdef(c.oid) not like '%bucket%'
		   and pg_get_constraintdef(c.oid) not like '%notify%'
		   and pg_get_constraintdef(c.oid) not like '%state%'
	loop
		execute format('alter table inbox_items drop constraint %I', r.conname);
	end loop;
end $$;

alter table inbox_items add constraint inbox_items_kind_check
	check (kind in (
		'permission_request', 'run_question', 'session_question', 'session_waiting', 'notice',
		'risk_review', 'sample_review',
		'bot_proposal', 'bot_failure', 'durable_execution', 'understanding_check', 'chat_message'
	));

alter table inbox_items add constraint inbox_items_source_kind_check
	check (source_kind in ('ses', 'qst', 'ntc', 'rvw', 'dex', 'msg', 'uch'));
