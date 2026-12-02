// Server API for the built-in LLM & lightweight web search gateway (V18, DEC-0247).
// Never sends or receives raw API keys; endpoints reference vault_item_id only.

import { call } from './workApi';

export type LlmScope = 'org' | 'personal';
export type LlmProviderKind = 'openai' | 'anthropic' | 'google' | 'openrouter' | 'ollama' | 'vllm' | 'llama_cpp' | 'lm_studio';
export type LlmExecutionPath = 'server_egress' | 'private_cidr_allowlisted' | 'client_local';
export type SearchProviderKind = 'ddgs' | 'tavily' | 'exa' | 'perplexity' | 'brave' | 'searxng' | 'firecrawl';

export type LlmEndpoint = {
  id: string;
  org_id: string;
  scope: LlmScope;
  owner_user_id: string | null;
  name: string;
  provider_kind: LlmProviderKind;
  execution_path: LlmExecutionPath;
  base_url: string;
  default_model: string;
  vault_item_id: string | null;
  allowed_cidrs: string[];
  fallback_endpoint_id: string | null;
  enabled: boolean;
  created_by_user_id: string;
  created_at: string;
  updated_at: string;
  can_manage: boolean;
};

export type LlmEndpointListResponse = {
  can_manage_gateway: boolean;
  items: LlmEndpoint[];
};

export type SearchProvider = {
  id: string;
  org_id: string;
  name: string;
  capability: 'web_search' | 'web_extract';
  provider_kind: SearchProviderKind;
  base_url: string;
  priority: number;
  vault_item_id: string | null;
  enabled: boolean;
  created_by_user_id: string;
  created_at: string;
  updated_at: string;
};

export type SearchProviderListResponse = {
  can_manage_gateway: boolean;
  items: SearchProvider[];
};

export type LlmUsageEvent = {
  id: string;
  endpoint_id: string;
  actor_kind: string;
  actor_id: string;
  model: string;
  prompt_tokens: number;
  completion_tokens: number;
  cost_usd_micros: number;
  status: string;
  created_at: string;
};

export type LlmUsageSummary = {
  total_calls: number;
  total_prompt_tokens: number;
  total_completion_tokens: number;
  total_cost_usd_micros: number;
  events: LlmUsageEvent[];
};

export type CreateLlmEndpointPayload = {
  scope: LlmScope;
  name: string;
  provider_kind: LlmProviderKind;
  execution_path: LlmExecutionPath;
  base_url: string;
  default_model: string;
  vault_item_id?: string | null;
  allowed_cidrs?: string[];
};

export type CreateSearchProviderPayload = {
  name: string;
  capability: 'web_search' | 'web_extract';
  provider_kind: SearchProviderKind;
  base_url: string;
  priority: number;
  vault_item_id?: string | null;
};

const enc = encodeURIComponent;

export const gatewayApi = {
  listEndpoints: (signal?: AbortSignal) => call<LlmEndpointListResponse>('GET', '/api/gateway/endpoints', undefined, signal),
  createEndpoint: (body: CreateLlmEndpointPayload) => call<LlmEndpoint>('POST', '/api/gateway/endpoints', body),
  toggleEndpoint: (id: string, enabled: boolean) => call<LlmEndpoint>('POST', `/api/gateway/endpoints/${enc(id)}/toggle`, { enabled }),
  usage: (signal?: AbortSignal) => call<LlmUsageSummary>('GET', '/api/gateway/usage', undefined, signal),
  listSearchProviders: (signal?: AbortSignal) => call<SearchProviderListResponse>('GET', '/api/gateway/search-providers', undefined, signal),
  createSearchProvider: (body: CreateSearchProviderPayload) => call<SearchProvider>('POST', '/api/gateway/search-providers', body),
  toggleSearchProvider: (id: string, enabled: boolean) => call<SearchProvider>('POST', `/api/gateway/search-providers/${enc(id)}/toggle`, { enabled }),
};
