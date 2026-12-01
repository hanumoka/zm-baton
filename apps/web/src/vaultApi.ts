// Server API for the built-in AES-256-GCM vault (DEC-0247, TSK-034 Slice 1).
// List and detail responses never include plaintext secrets, ciphertexts or DEKs.

import { call } from './workApi';

export type VaultScope = 'org' | 'team' | 'personal';
export type VaultItemKind = 'secret' | 'file' | 'account_pair';
export type VaultStatus = 'active' | 'retired' | 'revoked';

export type VaultItem = {
  id: string;
  org_id: string;
  scope: VaultScope;
  team_id: string | null;
  owner_user_id: string | null;
  item_kind: VaultItemKind;
  name: string;
  secret_ref: string;
  status: VaultStatus;
  description: string;
  current_version_no: number;
  kek_key_id: string;
  created_by_user_id: string;
  created_at: string;
  updated_at: string;
  retired_at: string | null;
  revoked_at: string | null;
  can_manage: boolean;
  can_revoke: boolean;
};

export type VaultVersionMeta = {
  id: string;
  version_no: number;
  kek_key_id: string;
  created_by_user_id: string;
  created_at: string;
  verified_at: string | null;
};

export type VaultSecurityStaff = {
  id: string;
  user_id: string;
  display_name: string;
  granted_by_owner_id: string;
  granted_at: string;
};

export type VaultAccessRequest = {
  id: string;
  requester_user_id: string;
  action: 'reveal' | 'revoke';
  reason: string;
  approved_by_user_id: string | null;
  created_at: string;
};

export type VaultListResponse = {
  can_manage_org_vault: boolean;
  active_kek_id: string;
  items: VaultItem[];
};

export type VaultItemDetail = {
  item: VaultItem;
  versions: VaultVersionMeta[];
  security_staff: VaultSecurityStaff[];
  access_requests: VaultAccessRequest[];
};

export type CreateVaultItemPayload = {
  scope: VaultScope;
  team_id?: string | null;
  item_kind: VaultItemKind;
  name: string;
  secret_ref: string;
  description: string;
  secret_value: string;
};

const enc = encodeURIComponent;

export const vaultApi = {
  list: (signal?: AbortSignal) => call<VaultListResponse>('GET', '/api/vault/items', undefined, signal),
  detail: (id: string, signal?: AbortSignal) => call<VaultItemDetail>('GET', `/api/vault/items/${enc(id)}`, undefined, signal),
  create: (body: CreateVaultItemPayload) => call<VaultItem>('POST', '/api/vault/items', body),
  rotate: (id: string, secretValue: string) =>
    call<VaultItem>('POST', `/api/vault/items/${enc(id)}/rotate`, { secret_value: secretValue }),
  retire: (id: string) => call<VaultItem>('POST', `/api/vault/items/${enc(id)}/retire`),
  revoke: (id: string, reason: string) => call<VaultItem>('POST', `/api/vault/items/${enc(id)}/revoke`, { reason }),
  grantSecurityStaff: (id: string, userId: string) =>
    call<VaultSecurityStaff>('POST', `/api/vault/items/${enc(id)}/security-staff`, { user_id: userId }),
  revokeSecurityStaff: (id: string, userId: string) =>
    call<void>('DELETE', `/api/vault/items/${enc(id)}/security-staff/${enc(userId)}`),
};
