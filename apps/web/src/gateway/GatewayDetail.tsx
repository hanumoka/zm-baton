import { Icon } from '../icons/Icon';
import type { LlmUsageSummary } from '../gatewayApi';
import { PATH_LABELS, type GatewayRowItem } from './GatewayList';

type Props = {
  item: GatewayRowItem;
  canManageGateway: boolean;
  usage: LlmUsageSummary | null;
  busy: boolean;
  actionError: string | null;
  onToggleLlm: (id: string, enabled: boolean) => Promise<void>;
  onToggleSearch: (id: string, enabled: boolean) => Promise<void>;
};

export function GatewayDetail({ item, canManageGateway, usage, busy, actionError, onToggleLlm, onToggleSearch }: Props) {
  if (item.kind === 'llm') {
    const ep = item.endpoint;
    const epEvents = (usage?.events ?? []).filter((e) => e.endpoint_id === ep.id);
    return (
      <div className="dt">
        <div className="dt-head">
          <h2>{ep.name}</h2>
          <div className="dt-meta">
            <span className={ep.enabled ? 'gw-pill' : 'gw-pill gw-pill-off'}>{ep.enabled ? '활성' : '비활성'}</span>
            <span>{ep.scope === 'org' ? '조직 공용' : '개인 전용'}</span>
            <span>{ep.provider_kind}</span>
            <span>{PATH_LABELS[ep.execution_path]}</span>
          </div>
        </div>
        {actionError && (
          <p role="alert" className="form-err">
            {actionError}
          </p>
        )}
        <div className="gw-sections">
          <section className="gw-section" aria-label="연결 정보">
            <h3>연결 정보</h3>
            <p className="gw-mono">{ep.base_url}</p>
            {ep.default_model && <p>기본 모델: {ep.default_model}</p>}
            {ep.vault_item_id && <p className="gw-mono">금고 참조: {ep.vault_item_id}</p>}
            {ep.allowed_cidrs.length > 0 && <p className="gw-mono">허용 CIDR: {ep.allowed_cidrs.join(', ')}</p>}
            {ep.execution_path === 'client_local' && (
              <p>개인 PC 로컬 LLM은 중앙 서버에서 직접 호출하지 않고 로컬 클라이언트에서 직접 호출한다.</p>
            )}
          </section>
          <section className="gw-section" aria-label="상태 전환">
            <h3>사용 여부</h3>
            {!ep.can_manage ? (
              <p className="gw-lock">
                <Icon name="lock" />
                <span>조직 LLM 엔드포인트의 활성·비활성 전환은 조직 소유자만 한다.</span>
              </p>
            ) : (
              <div>
                <button type="button" onClick={() => void onToggleLlm(ep.id, !ep.enabled)} disabled={busy}>
                  {ep.enabled ? '비활성화' : '다시 활성화'}
                </button>
              </div>
            )}
          </section>
          <section className="gw-section" aria-label="사용량 요약">
            <h3>게이트웨이 사용량</h3>
            <div className="gw-metrics">
              <span>
                전체 호출 <strong>{usage?.total_calls ?? 0}</strong>건
              </span>
              <span>
                입력 토큰 <strong>{usage?.total_prompt_tokens ?? 0}</strong>
              </span>
              <span>
                출력 토큰 <strong>{usage?.total_completion_tokens ?? 0}</strong>
              </span>
              <span>
                이 엔드포인트 최근 기록 <strong>{epEvents.length}</strong>건
              </span>
            </div>
          </section>
        </div>
      </div>
    );
  }

  const sp = item.provider;
  return (
    <div className="dt">
      <div className="dt-head">
        <h2>{sp.name}</h2>
        <div className="dt-meta">
          <span className={sp.enabled ? 'gw-pill' : 'gw-pill gw-pill-off'}>{sp.enabled ? '활성' : '비활성'}</span>
          <span>웹 검색 공급자</span>
          <span>{sp.provider_kind}</span>
          <span>우선순위 {sp.priority}</span>
        </div>
      </div>
      {actionError && (
        <p role="alert" className="form-err">
          {actionError}
        </p>
      )}
      <div className="gw-sections">
        <section className="gw-section" aria-label="검색 공급자 정보">
          <h3>연결 정보</h3>
          <p className="gw-mono">{sp.base_url}</p>
          <p>사설·루프백·클라우드 메타데이터 IP와 HTTP 리다이렉트는 SSRF 방어로 자동 차단된다.</p>
          {sp.vault_item_id && <p className="gw-mono">금고 참조: {sp.vault_item_id}</p>}
        </section>
        <section className="gw-section" aria-label="상태 전환">
          <h3>사용 여부</h3>
          {!canManageGateway ? (
            <p className="gw-lock">
              <Icon name="lock" />
              <span>웹 검색 공급자의 활성·비활성 전환은 조직 소유자만 한다.</span>
            </p>
          ) : (
            <div>
              <button type="button" onClick={() => void onToggleSearch(sp.id, !sp.enabled)} disabled={busy}>
                {sp.enabled ? '비활성화' : '다시 활성화'}
              </button>
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
