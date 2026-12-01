import type { VaultItem, VaultScope, VaultStatus } from '../vaultApi';

export const SCOPE_LABELS: Record<VaultScope, string> = {
  org: '조직',
  team: '팀',
  personal: '개인',
};

export const STATUS_LABELS: Record<VaultStatus, string> = {
  active: '사용 중',
  retired: '폐기됨',
  revoked: '긴급 철회됨',
};

type Props = {
  items: VaultItem[];
  selected: string | null;
  onSelect: (id: string) => void;
};

export function VaultList({ items, selected, onSelect }: Props) {
  return (
    <ul className="rows" aria-label="금고 항목 목록">
      {items.map((item) => (
        <li key={item.id}>
          <button
            type="button"
            data-row={item.id}
            className={item.id === selected ? 'row is-on' : 'row'}
            aria-current={item.id === selected ? 'true' : undefined}
            onClick={() => onSelect(item.id)}
          >
            <span className="row-top">
              <span className="row-title">{item.name}</span>
              <span className={`vlt-status vlt-status-${item.status}`}>{STATUS_LABELS[item.status]}</span>
            </span>
            <span className="row-meta">
              <span>{SCOPE_LABELS[item.scope]}</span>
              <span className="vlt-ref">{item.secret_ref}</span>
              <span>v{item.current_version_no}</span>
            </span>
          </button>
        </li>
      ))}
    </ul>
  );
}
