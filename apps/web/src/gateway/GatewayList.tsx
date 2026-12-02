import type { LlmEndpoint, LlmExecutionPath, SearchProvider } from '../gatewayApi';

export const PATH_LABELS: Record<LlmExecutionPath, string> = {
  server_egress: '외부 공용 API',
  private_cidr_allowlisted: '사내 허용 CIDR 로컬 LLM',
  client_local: '개인 PC 로컬 LLM',
};

export type GatewayRowItem =
  | { kind: 'llm'; id: string; endpoint: LlmEndpoint }
  | { kind: 'search'; id: string; provider: SearchProvider };

type Props = {
  items: GatewayRowItem[];
  selected: string | null;
  onSelect: (id: string) => void;
};

export function GatewayList({ items, selected, onSelect }: Props) {
  return (
    <ul className="rows" aria-label="게이트웨이 엔드포인트와 검색 공급자 목록">
      {items.map((entry) => {
        const isOn = entry.id === selected;
        if (entry.kind === 'llm') {
          const ep = entry.endpoint;
          return (
            <li key={entry.id}>
              <button
                type="button"
                data-row={entry.id}
                className={isOn ? 'row is-on' : 'row'}
                aria-current={isOn ? 'true' : undefined}
                onClick={() => onSelect(entry.id)}
              >
                <span className="row-top">
                  <span className="row-title">{ep.name}</span>
                  <span className={ep.enabled ? 'gw-pill' : 'gw-pill gw-pill-off'}>{ep.enabled ? '활성' : '비활성'}</span>
                </span>
                <span className="row-meta">
                  <span>LLM</span>
                  <span>{ep.provider_kind}</span>
                  <span>{PATH_LABELS[ep.execution_path]}</span>
                  {ep.default_model && <span className="gw-mono">{ep.default_model}</span>}
                </span>
              </button>
            </li>
          );
        }
        const sp = entry.provider;
        return (
          <li key={entry.id}>
            <button
              type="button"
              data-row={entry.id}
              className={isOn ? 'row is-on' : 'row'}
              aria-current={isOn ? 'true' : undefined}
              onClick={() => onSelect(entry.id)}
            >
              <span className="row-top">
                <span className="row-title">{sp.name}</span>
                <span className={sp.enabled ? 'gw-pill' : 'gw-pill gw-pill-off'}>{sp.enabled ? '활성' : '비활성'}</span>
              </span>
              <span className="row-meta">
                <span>웹 검색</span>
                <span>{sp.provider_kind}</span>
                <span>우선순위 {sp.priority}</span>
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}
