-- V1.0 Slice 1: built-in AES-256-GCM envelope-encrypted vault core (DEC-0247, TSK-034).
-- Keeps metadata (`vault_items`), immutable encrypted secret versions (`vault_item_versions`),
-- designated security-staff emergency revocation scopes (`vault_security_staff_scopes`) and
-- reveal/revoke audit requests (`vault_access_requests`).
-- Plaintext secrets are never stored in any column; `vault_item_versions` and
-- `vault_security_staff_scopes` are NOT_EXPORTED in ExportService.

create table vault_items (
	-- `vlt_<uuidv7>`.
	id text primary key,
	org_id text not null references organizations (id),
	scope text not null check (scope in ('org', 'team', 'personal')),
	team_id text references teams (id),
	owner_user_id text references users (id),
	item_kind text not null default 'secret' check (item_kind in ('secret', 'file', 'account_pair')),
	name text not null check (char_length(name) between 1 and 120),
	-- Public reference handle (e.g. `openai.api_key`), never a secret value.
	secret_ref text not null check (secret_ref ~ '^[a-z0-9][a-z0-9._:-]{1,99}$'),
	-- `retired`: normal retirement (DEC-0224); `revoked`: emergency revocation (DEC-0226).
	status text not null default 'active' check (status in ('active', 'retired', 'revoked')),
	description text not null default '' check (char_length(description) <= 500),
	created_by_user_id text not null references users (id),
	created_at timestamptz not null default now(),
	updated_at timestamptz not null default now(),
	retired_at timestamptz,
	revoked_at timestamptz,
	unique (org_id, secret_ref),
	check (
		(scope = 'org' and team_id is null and owner_user_id is null)
		or (scope = 'team' and team_id is not null and owner_user_id is null)
		or (scope = 'personal' and team_id is null and owner_user_id is not null)
	)
);

create index vault_items_by_org_status on vault_items (org_id, status, updated_at desc);
create index vault_items_by_owner on vault_items (owner_user_id) where owner_user_id is not null;
create index vault_items_by_team on vault_items (team_id) where team_id is not null;

-- Immutable AES-256-GCM envelope-encrypted versions. Never exported (`NOT_EXPORTED`).
create table vault_item_versions (
	-- `vlv_<uuidv7>`.
	id text primary key,
	vault_item_id text not null references vault_items (id),
	version_no integer not null check (version_no >= 1),
	encrypted_dek text not null check (char_length(encrypted_dek) between 16 and 4096),
	ciphertext_or_blob_ref text not null check (char_length(ciphertext_or_blob_ref) between 16 and 131072),
	kek_key_id text not null check (char_length(kek_key_id) between 1 and 64),
	created_by_user_id text not null references users (id),
	created_at timestamptz not null default now(),
	verified_at timestamptz,
	unique (vault_item_id, version_no)
);

create index vault_item_versions_by_item on vault_item_versions (vault_item_id, version_no desc);

-- Designated security staff emergency revocation scopes (DEC-0228, DEC-0230). Never exported.
create table vault_security_staff_scopes (
	-- `vss_<uuidv7>`.
	id text primary key,
	org_id text not null references organizations (id),
	user_id text not null references users (id),
	vault_item_id text not null references vault_items (id),
	granted_by_owner_id text not null references users (id),
	granted_at timestamptz not null default now(),
	unique (user_id, vault_item_id)
);

create index vault_security_staff_by_item on vault_security_staff_scopes (vault_item_id);
create index vault_security_staff_by_user on vault_security_staff_scopes (org_id, user_id);

-- Audit ledger of exceptional plaintext reveals and emergency revocations.
create table vault_access_requests (
	-- `var_<uuidv7>`.
	id text primary key,
	org_id text not null references organizations (id),
	vault_item_id text not null references vault_items (id),
	requester_user_id text not null references users (id),
	action text not null check (action in ('reveal', 'revoke')),
	reason text not null check (char_length(reason) between 3 and 500),
	approved_by_user_id text references users (id),
	created_at timestamptz not null default now()
);

create index vault_access_requests_by_item on vault_access_requests (vault_item_id, created_at desc);
