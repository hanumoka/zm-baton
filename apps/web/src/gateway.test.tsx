import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import type { LlmEndpoint, SearchProvider } from './gatewayApi';
import { GatewayDetail } from './gateway/GatewayDetail';
import { GatewayForm } from './gateway/GatewayForm';
import { GatewayList } from './gateway/GatewayList';

const sampleEndpoint = (over: Partial<LlmEndpoint> = {}): LlmEndpoint => ({
  id: 'lep_019a0000-0000-7000-8000-000000000001',
  org_id: 'org_owner',
  scope: 'org',
  owner_user_id: null,
  name: '사내 Ollama',
  provider_kind: 'ollama',
  execution_path: 'private_cidr_allowlisted',
  base_url: 'http://192.168.10.5:11434',
  default_model: 'qwen2.5:14b',
  vault_item_id: null,
  allowed_cidrs: ['192.168.10.0/24'],
  fallback_endpoint_id: null,
  enabled: true,
  created_by_user_id: 'usr_owner',
  created_at: '2026-12-02T00:00:00Z',
  updated_at: '2026-12-02T00:00:00Z',
  can_manage: true,
  ...over,
});

const sampleSearch = (over: Partial<SearchProvider> = {}): SearchProvider => ({
  id: 'spr_019a0000-0000-7000-8000-000000000002',
  org_id: 'org_owner',
  name: 'Tavily 기본 검색',
  capability: 'web_search',
  provider_kind: 'tavily',
  base_url: 'https://api.tavily.com',
  priority: 10,
  vault_item_id: 'vlt_019a0000-0000-7000-8000-000000000003',
  enabled: true,
  created_by_user_id: 'usr_owner',
  created_at: '2026-12-02T00:00:00Z',
  updated_at: '2026-12-02T00:00:00Z',
  ...over,
});

describe('gateway screen', () => {
  it('renders LLM endpoints and search providers with data-row and path labels', () => {
    const html = renderToStaticMarkup(
      <GatewayList
        items={[
          { kind: 'llm', id: 'lep_1', endpoint: sampleEndpoint({ id: 'lep_1' }) },
          { kind: 'search', id: 'spr_1', provider: sampleSearch({ id: 'spr_1' }) },
        ]}
        selected="lep_1"
        onSelect={() => {}}
      />,
    );
    expect(html).toContain('data-row="lep_1"');
    expect(html).toContain('data-row="spr_1"');
    expect(html).toContain('사내 허용 CIDR 로컬 LLM');
    expect(html).toContain('Tavily 기본 검색');
  });

  it('locks org gateway and search provider registration for non-owners', () => {
    const html = renderToStaticMarkup(
      <GatewayForm
        canManageGateway={false}
        busy={false}
        error={null}
        onCreateLlm={async () => {}}
        onCreateSearch={async () => {}}
        onCancel={() => {}}
      />,
    );
    expect(html).toContain('조직 LLM 엔드포인트·사내 허용 CIDR·웹 검색 공급자 관리는 조직 소유자만 한다');
    expect(html).toContain('value="org" disabled=""');
  });

  it('shows lock notice for non-owner viewing org endpoint and explains client_local isolation', () => {
    const nonOwnerHtml = renderToStaticMarkup(
      <GatewayDetail
        item={{ kind: 'llm', id: 'lep_1', endpoint: sampleEndpoint({ can_manage: false }) }}
        canManageGateway={false}
        usage={{ total_calls: 3, total_prompt_tokens: 100, total_completion_tokens: 50, total_cost_usd_micros: 500, events: [] }}
        busy={false}
        actionError={null}
        onToggleLlm={async () => {}}
        onToggleSearch={async () => {}}
      />,
    );
    expect(nonOwnerHtml).toContain('조직 LLM 엔드포인트의 활성·비활성 전환은 조직 소유자만 한다');

    const localHtml = renderToStaticMarkup(
      <GatewayDetail
        item={{
          kind: 'llm',
          id: 'lep_2',
          endpoint: sampleEndpoint({ id: 'lep_2', scope: 'personal', execution_path: 'client_local', allowed_cidrs: [] }),
        }}
        canManageGateway={false}
        usage={null}
        busy={false}
        actionError={null}
        onToggleLlm={async () => {}}
        onToggleSearch={async () => {}}
      />,
    );
    expect(localHtml).toContain('개인 PC 로컬 LLM은 중앙 서버에서 직접 호출하지 않고');
  });
});
