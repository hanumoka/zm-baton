import { useState, type FormEvent } from 'react';
import { Icon } from '../icons/Icon';
import type { VaultItemDetail } from '../vaultApi';
import { SCOPE_LABELS, STATUS_LABELS } from './VaultList';

type Props = {
  detail: VaultItemDetail;
  busy: boolean;
  actionError: string | null;
  onRotate: (id: string, secretValue: string) => Promise<void>;
  onRetire: (id: string) => Promise<void>;
  onRevoke: (id: string, reason: string) => Promise<void>;
};

export function VaultDetail({ detail, busy, actionError, onRotate, onRetire, onRevoke }: Props) {
  const { item, versions, security_staff: staff, access_requests: requests } = detail;
  const [nextSecret, setNextSecret] = useState('');
  const [revokeReason, setRevokeReason] = useState('');

  async function submitRotate(e: FormEvent) {
    e.preventDefault();
    if (!nextSecret.trim()) return;
    await onRotate(item.id, nextSecret);
    setNextSecret('');
  }

  async function submitRevoke(e: FormEvent) {
    e.preventDefault();
    if (revokeReason.trim().length < 3) return;
    await onRevoke(item.id, revokeReason.trim());
    setRevokeReason('');
  }

  return (
    <div className="dt">
      <div className="dt-head">
        <h2>{item.name}</h2>
        <div className="dt-meta">
          <span className={`vlt-status vlt-status-${item.status}`}>{STATUS_LABELS[item.status]}</span>
          <span>{SCOPE_LABELS[item.scope]} 금고</span>
          <span className="vlt-ref">{item.secret_ref}</span>
          <span>버전 v{item.current_version_no}</span>
          <span className="vlt-ref">KEK {item.kek_key_id}</span>
        </div>
        {item.description && <p>{item.description}</p>}
      </div>

      {actionError && (
        <p role="alert" className="form-err">
          {actionError}
        </p>
      )}

      <div className="vlt-actions">
        <section className="vlt-box" aria-label="키 회전과 일반 폐기">
          <h3>키 회전·일반 폐기</h3>
          {!item.can_manage ? (
            <p className="vlt-lock">
              <Icon name="lock" />
              <span>조직 금고의 키 회전·일반 폐기·원문 열람은 조직 소유자만 한다.</span>
            </p>
          ) : item.status !== 'active' ? (
            <p>현재 상태({STATUS_LABELS[item.status]})에서는 키 회전이나 일반 폐기를 할 수 없다.</p>
          ) : (
            <>
              <form className="vlt-inline" onSubmit={(e) => void submitRotate(e)}>
                <input
                  type="password"
                  autoComplete="new-password"
                  value={nextSecret}
                  onChange={(e) => setNextSecret(e.target.value)}
                  placeholder="새 비밀값 입력 (새 불변 버전으로 암호화)"
                  aria-label="새 비밀값"
                  disabled={busy}
                />
                <button type="submit" disabled={busy || !nextSecret.trim()}>
                  키 회전
                </button>
              </form>
              <div className="vlt-inline">
                <button type="button" onClick={() => void onRetire(item.id)} disabled={busy}>
                  일반 폐기 (retired)
                </button>
              </div>
            </>
          )}
        </section>

        <section className="vlt-box" aria-label="긴급 철회">
          <h3>긴급 철회 (revoked)</h3>
          <p>유출 의심 시 즉시 사용을 차단한다. 긴급 철회된 항목은 되돌리거나 원문을 열람할 수 없다.</p>
          {!item.can_revoke ? (
            <p className="vlt-lock">
              <Icon name="lock" />
              <span>긴급 철회는 조직 소유자 또는 이 항목에 지정된 보안 담당자만 한다.</span>
            </p>
          ) : item.status === 'revoked' ? (
            <p>이미 긴급 철회된 항목이다.</p>
          ) : (
            <form className="vlt-inline" onSubmit={(e) => void submitRevoke(e)}>
              <input
                value={revokeReason}
                onChange={(e) => setRevokeReason(e.target.value)}
                placeholder="긴급 철회 사유 (3자 이상 필수)"
                aria-label="긴급 철회 사유"
                minLength={3}
                maxLength={500}
                disabled={busy}
              />
              <button type="submit" className="vlt-danger" disabled={busy || revokeReason.trim().length < 3}>
                긴급 철회
              </button>
            </form>
          )}
        </section>

        <section className="vlt-box" aria-label="암호화 판본 이력">
          <h3>암호화 판본 ({versions.length}개)</h3>
          <ul className="vlt-list">
            {versions.map((v) => (
              <li key={v.id}>
                <span>v{v.version_no}</span>
                <span className="vlt-ref">KEK {v.kek_key_id}</span>
                <span className="vlt-ref">{v.created_at}</span>
              </li>
            ))}
          </ul>
        </section>

        {item.can_manage && item.scope !== 'personal' && (
          <section className="vlt-box" aria-label="지정 보안 담당자">
            <h3>지정 보안 담당자 (긴급 철회 전용)</h3>
            {staff.length === 0 ? (
              <p>이 항목에 지정된 보안 담당자가 없다.</p>
            ) : (
              <ul className="vlt-list">
                {staff.map((s) => (
                  <li key={s.id}>
                    <span>{s.display_name} ({s.user_id})</span>
                    <span className="vlt-ref">{s.granted_at}</span>
                  </li>
                ))}
              </ul>
            )}
          </section>
        )}

        <section className="vlt-box" aria-label="열람·철회 요청 이력">
          <h3>열람·철회 요청 이력 ({requests.length}건)</h3>
          {requests.length === 0 ? (
            <p>기록된 원문 열람이나 긴급 철회 요청이 없다.</p>
          ) : (
            <ul className="vlt-list">
              {requests.map((r) => (
                <li key={r.id}>
                  <span>{r.action === 'revoke' ? '긴급 철회' : '원문 열람'}</span>
                  <span>{r.reason}</span>
                  <span className="vlt-ref">{r.requester_user_id}</span>
                </li>
              ))}
            </ul>
          )}
        </section>
      </div>
    </div>
  );
}
