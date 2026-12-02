-- V1.0 Slice 2: commercial & local LLM gateway and lightweight web search gateway (DEC-0247, TSK-034).
-- Keeps `ai_accounts` as the local CLI/subscription ledger; adds `llm_endpoints`, `llm_usage_events`
-- and `search_providers` as the single source of truth for gateway routing and token/cost accounting.
-- Never stores plaintext API keys or personal subscription setup-tokens (references `vault_items` only).

create table llm_endpoints (
	-- `lep_<uuidv7>`.
	id text primary key,
	org_id text not null references organizations (id),
	scope text not null check (scope in ('org', 'personal')),
	owner_user_id text references users (id),
	name text not null check (char_length(name) between 1 and 120),
	provider_kind text not null
		check (provider_kind in ('openai', 'anthropic', 'google', 'openrouter', 'ollama', 'vllm', 'llama_cpp', 'lm_studio')),
	execution_path text not null
		check (execution_path in ('server_egress', 'private_cidr_allowlisted', 'client_local')),
	base_url text not null check (char_length(base_url) between 8 and 500),
	default_model text not null default '' check (char_length(default_model) <= 120),
	vault_item_id text references vault_items (id),
	-- Explicit owner-configured CIDR allowlist used only when execution_path = 'private_cidr_allowlisted'.
	allowed_cidrs text[] not null default '{}',
	fallback_endpoint_id text references llm_endpoints (id),
	enabled boolean not null default true,
	created_by_user_id text not null references users (id),
	created_at timestamptz not null default now(),
	updated_at timestamptz not null default now(),
	check (
		(scope = 'org' and owner_user_id is null)
		or (scope = 'personal' and owner_user_id is not null)
	),
	-- DEC-0247: server/internal private CIDR allowlist is org owner-only; personal local LLMs use client_local.
	check (execution_path <> 'private_cidr_allowlisted' or scope = 'org'),
	check (fallback_endpoint_id is null or fallback_endpoint_id <> id)
);

create index llm_endpoints_by_org on llm_endpoints (org_id, enabled, updated_at desc);
create index llm_endpoints_by_owner on llm_endpoints (owner_user_id) where owner_user_id is not null;

-- Gateway token and cost accounting ledger (never stores prompt/completion text or secret keys).
create table llm_usage_events (
	-- `lus_<uuidv7>`.
	id text primary key,
	org_id text not null references organizations (id),
	endpoint_id text not null references llm_endpoints (id),
	virtual_key_id text,
	actor_kind text not null check (actor_kind in ('person', 'bot', 'session', 'system')),
	actor_id text not null check (char_length(actor_id) between 1 and 120),
	model text not null check (char_length(model) between 1 and 120),
	prompt_tokens integer not null default 0 check (prompt_tokens >= 0),
	completion_tokens integer not null default 0 check (completion_tokens >= 0),
	cost_usd_micros bigint not null default 0 check (cost_usd_micros >= 0),
	status text not null default 'ok' check (status in ('ok', 'error', 'blocked')),
	created_at timestamptz not null default now()
);

create index llm_usage_events_by_org on llm_usage_events (org_id, created_at desc);
create index llm_usage_events_by_endpoint on llm_usage_events (endpoint_id, created_at desc);

-- Lightweight web search providers (DEC-0247: public egress only, SSRF private/metadata IPs always blocked).
create table search_providers (
	-- `spr_<uuidv7>`.
	id text primary key,
	org_id text not null references organizations (id),
	name text not null check (char_length(name) between 1 and 120),
	capability text not null default 'web_search' check (capability in ('web_search', 'web_extract')),
	provider_kind text not null
		check (provider_kind in ('ddgs', 'tavily', 'exa', 'perplexity', 'brave', 'searxng', 'firecrawl')),
	base_url text not null check (char_length(base_url) between 8 and 500),
	priority integer not null default 100 check (priority between 1 and 10000),
	vault_item_id text references vault_items (id),
	enabled boolean not null default true,
	created_by_user_id text not null references users (id),
	created_at timestamptz not null default now(),
	updated_at timestamptz not null default now(),
	unique (org_id, name)
);

create index search_providers_by_org on search_providers (org_id, enabled, priority, id);
