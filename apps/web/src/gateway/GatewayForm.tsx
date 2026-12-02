import { useState, type FormEvent } from 'react';
import { Icon } from '../icons/Icon';
import type {
  CreateLlmEndpointPayload,
  CreateSearchProviderPayload,
  LlmExecutionPath,
  LlmProviderKind,
  LlmScope,
  SearchProviderKind,
} from '../gatewayApi';

type Props = {
  canManageGateway: boolean;
  busy: boolean;
  error: string | null;
  onCreateLlm: (payload: CreateLlmEndpointPayload) => Promise<void>;
  onCreateSearch: (payload: CreateSearchProviderPayload) => Promise<void>;
  onCancel: () => void;
};

export function GatewayForm({ canManageGateway, busy, error, onCreateLlm, onCreateSearch, onCancel }: Props) {
  const [tab, setTab] = useState<'llm' | 'search'>('llm');
  const [scope, setScope] = useState<LlmScope>(canManageGateway ? 'org' : 'personal');
  const [name, setName] = useState('');
  const [providerKind, setProviderKind] = useState<LlmProviderKind>('openai');
  const [executionPath, setExecutionPath] = useState<LlmExecutionPath>(canManageGateway ? 'server_egress' : 'client_local');
  const [baseUrl, setBaseUrl] = useState('');
  const [defaultModel, setDefaultModel] = useState('');
  const [vaultItemId, setVaultItemId] = useState('');
  const [cidrsText, setCidrsText] = useState('');

  const [searchKind, setSearchKind] = useState<SearchProviderKind>('ddgs');
  const [priority, setPriority] = useState('100');

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (tab === 'llm') {
      const cidrs = cidrsText
        .split(/[,\s]+/)
        .map((s) => s.trim())
        .filter(Boolean);
      await onCreateLlm({
        scope,
        name: name.trim(),
        provider_kind: providerKind,
        execution_path: executionPath,
        base_url: baseUrl.trim(),
        default_model: defaultModel.trim(),
        vault_item_id: vaultItemId.trim() || null,
        allowed_cidrs: executionPath === 'private_cidr_allowlisted' ? cidrs : [],
      });
      return;
    }
    await onCreateSearch({
      name: name.trim(),
      capability: 'web_search',
      provider_kind: searchKind,
      base_url: baseUrl.trim(),
      priority: Number(priority) || 100,
      vault_item_id: vaultItemId.trim() || null,
    });
  }

  return (
    <form className="form" onSubmit={(e) => void submit(e)} aria-label="새 게이트웨이 공급자 등록">
      <h2>새 게이트웨이 등록</h2>
      <div className="gw-tabs" role="tablist" aria-label="등록 종류">
        <button type="button" role="tab" aria-selected={tab === 'llm'} onClick={() => setTab('llm')}>
          LLM 엔드포인트
        </button>
        <button type="button" role="tab" aria-selected={tab === 'search'} onClick={() => setTab('search')} disabled={!canManageGateway}>
          웹 검색 공급자
        </button>
      </div>
      {error && (
        <p role="alert" className="form-err">
          {error}
        </p>
      )}
      {!canManageGateway && (
        <p className="gw-lock">
          <Icon name="lock" />
          <span>조직 LLM 엔드포인트·사내 허용 CIDR·웹 검색 공급자 관리는 조직 소유자만 한다. 개인 PC 로컬 LLM(client_local)이나 개인 엔드포인트만 등록할 수 있다.</span>
        </p>
      )}

      {tab === 'llm' ? (
        <>
          <label className="field">
            <span>범위</span>
            <select value={scope} onChange={(e) => setScope(e.target.value as LlmScope)} disabled={busy}>
              <option value="personal">개인 (본인 전용)</option>
              <option value="org" disabled={!canManageGateway}>
                조직 공용 (조직 소유자 전용)
              </option>
            </select>
          </label>
          <label className="field">
            <span>공급자 종류</span>
            <select value={providerKind} onChange={(e) => setProviderKind(e.target.value as LlmProviderKind)} disabled={busy}>
              <option value="openai">openai</option>
              <option value="anthropic">anthropic</option>
              <option value="google">google</option>
              <option value="openrouter">openrouter</option>
              <option value="ollama">ollama</option>
              <option value="vllm">vllm</option>
              <option value="llama_cpp">llama_cpp</option>
              <option value="lm_studio">lm_studio</option>
            </select>
          </label>
          <label className="field">
            <span>실행 경로</span>
            <select value={executionPath} onChange={(e) => setExecutionPath(e.target.value as LlmExecutionPath)} disabled={busy}>
              <option value="server_egress">외부 공용 API (server_egress)</option>
              <option value="private_cidr_allowlisted" disabled={scope !== 'org' || !canManageGateway}>
                사내 허용 CIDR 로컬 LLM (조직 소유자 전용)
              </option>
              <option value="client_local">개인 PC 로컬 LLM (client_local, 중앙 서버 직접 호출 금지)</option>
            </select>
          </label>
          <label className="field">
            <span>이름</span>
            <input value={name} onChange={(e) => setName(e.target.value)} placeholder="예: 조직 OpenAI 공용" required maxLength={120} disabled={busy} />
          </label>
          <label className="field">
            <span>기본 주소 (base_url)</span>
            <input value={baseUrl} onChange={(e) => setBaseUrl(e.target.value)} placeholder="예: https://api.openai.com" required maxLength={500} disabled={busy} />
          </label>
          <label className="field">
            <span>기본 모델</span>
            <input value={defaultModel} onChange={(e) => setDefaultModel(e.target.value)} placeholder="예: gpt-4o-mini" maxLength={120} disabled={busy} />
          </label>
          <label className="field">
            <span>연결할 금고 항목 ID (선택, 평문 API 키 입력 금지)</span>
            <input value={vaultItemId} onChange={(e) => setVaultItemId(e.target.value)} placeholder="예: vlt_..." disabled={busy} />
          </label>
          {executionPath === 'private_cidr_allowlisted' && (
            <label className="field">
              <span>허용 CIDR 목록 (쉼표·공백 구분, 메타데이터 169.254.0.0/16 금지)</span>
              <input value={cidrsText} onChange={(e) => setCidrsText(e.target.value)} placeholder="예: 192.168.10.0/24" required disabled={busy} />
            </label>
          )}
        </>
      ) : (
        <>
          <label className="field">
            <span>검색 공급자 종류</span>
            <select value={searchKind} onChange={(e) => setSearchKind(e.target.value as SearchProviderKind)} disabled={busy}>
              <option value="ddgs">ddgs (경량 무료)</option>
              <option value="tavily">tavily</option>
              <option value="exa">exa</option>
            </select>
          </label>
          <label className="field">
            <span>이름</span>
            <input value={name} onChange={(e) => setName(e.target.value)} placeholder="예: 기본 웹 검색" required maxLength={120} disabled={busy} />
          </label>
          <label className="field">
            <span>기본 주소 (base_url, 공인 주소만 허용)</span>
            <input value={baseUrl} onChange={(e) => setBaseUrl(e.target.value)} placeholder="예: https://api.tavily.com" required maxLength={500} disabled={busy} />
          </label>
          <label className="field">
            <span>우선순위 (낮을수록 먼저 사용)</span>
            <input type="number" min={1} max={10000} value={priority} onChange={(e) => setPriority(e.target.value)} disabled={busy} />
          </label>
          <label className="field">
            <span>연결할 조직 금고 항목 ID (선택)</span>
            <input value={vaultItemId} onChange={(e) => setVaultItemId(e.target.value)} placeholder="예: vlt_..." disabled={busy} />
          </label>
        </>
      )}

      <div className="form-actions">
        <button type="submit" className="btn-primary" disabled={busy || !name.trim() || !baseUrl.trim()}>
          {busy ? '등록 중…' : '등록'}
        </button>
        <button type="button" onClick={onCancel} disabled={busy}>
          취소
        </button>
      </div>
    </form>
  );
}
