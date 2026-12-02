-- V1.0 Slice 5 (DEC-0246, DEC-0248): ExplanationCard, 2-tier understanding checks,
-- unified cognitive/technical/intent debt ledger, document_versions section/code anchors,
-- and per-user home view preference (Option D: inbox_debt default, chat_bot, project_wiki).
-- Existing V1..V19 tables and documents.version optimistic lock remain untouched.

create table explanation_cards (
	-- `exp_<uuidv7>`
	id text primary key,
	org_id text not null references organizations (id),
	project_id text references projects (id),
	work_item_id text references work_items (id),
	run_id text references runs (id),
	agent_session_id text references agent_sessions (id),
	review_item_id text references review_items (id),
	revision integer not null default 1 check (revision >= 1),
	risk_tier text not null default 'standard' check (risk_tier in ('standard', 'critical_hotspot')),
	intent_summary text not null,
	logical_cohorts_json jsonb not null default '[]'::jsonb,
	mermaid_diagram text,
	audience_views_json jsonb not null default '{}'::jsonb,
	source_ref text,
	created_by text not null,
	created_at timestamptz not null default now(),
	updated_at timestamptz not null default now()
);

create index explanation_cards_by_review on explanation_cards (org_id, review_item_id, revision desc);
create index explanation_cards_by_work on explanation_cards (org_id, work_item_id, revision desc);

create table understanding_checks (
	-- `uch_<uuidv7>`: personal understanding confirmation evidence.
	-- DEC-0092 §4 / DEC-0248: strictly personal (owner-only read, never exposed to admins or exports).
	id text primary key,
	org_id text not null references organizations (id),
	explanation_card_id text not null references explanation_cards (id) on delete cascade,
	user_id text not null references users (id),
	risk_tier text not null check (risk_tier in ('standard', 'critical_hotspot')),
	confirm_note text,
	confirmed_revision integer not null check (confirmed_revision >= 1),
	confirmed_at timestamptz not null default now(),
	unique (explanation_card_id, user_id, confirmed_revision),
	constraint understanding_checks_critical_note check (
		risk_tier <> 'critical_hotspot'
		or (confirm_note is not null and char_length(btrim(confirm_note)) >= 5)
	)
);

create index understanding_checks_by_user on understanding_checks (user_id, confirmed_at desc);

create table debt_ledger (
	-- `dbt_<uuidv7>`: unified cognitive / technical / intent debt ledger synced with review_items and notices.
	id text primary key,
	org_id text not null references organizations (id),
	project_id text references projects (id),
	debt_kind text not null check (debt_kind in ('cognitive', 'technical', 'intent')),
	severity text not null check (severity in ('low', 'medium', 'high', 'critical')),
	title text not null,
	summary text,
	source_kind text not null,
	source_id text not null,
	churn_complexity_score integer not null default 0 check (churn_complexity_score >= 0),
	status text not null default 'open' check (status in ('open', 'resolved', 'waived')),
	resolved_by text,
	resolved_at timestamptz,
	created_at timestamptz not null default now(),
	updated_at timestamptz not null default now(),
	constraint debt_ledger_resolved_together check ((status = 'open') = (resolved_at is null))
);

create unique index debt_ledger_one_open_source
	on debt_ledger (org_id, debt_kind, source_kind, source_id)
	where status = 'open';
create index debt_ledger_by_org_status on debt_ledger (org_id, status, debt_kind, updated_at desc);

-- Immutable document_versions gain section-hash and linked-code anchors without altering documents.version lock.
alter table document_versions
	add column section_hashes_json jsonb not null default '{}'::jsonb,
	add column linked_code_refs_json jsonb not null default '[]'::jsonb;

-- Option D configurable start screen (DEC-0246 §4): default Option B (inbox_debt), switchable to A or C.
alter table users
	add column home_view_pref text not null default 'inbox_debt'
	constraint users_home_view_pref check (home_view_pref in ('inbox_debt', 'chat_bot', 'project_wiki'));
