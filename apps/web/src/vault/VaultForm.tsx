import { useState, type FormEvent } from 'react';
import { Icon } from '../icons/Icon';
import type { CreateVaultItemPayload, VaultItemKind, VaultScope } from '../vaultApi';

type Props = {
  canManageOrgVault: boolean;
  busy: boolean;
  error: string | null;
  onSubmit: (payload: CreateVaultItemPayload) => Promise<void>;
  onCancel: () => void;
};

export function VaultForm({ canManageOrgVault, busy, error, onSubmit, onCancel }: Props) {
  const [scope, setScope] = useState<VaultScope>(canManageOrgVault ? 'org' : 'personal');
  const [itemKind, setItemKind] = useState<VaultItemKind>('secret');
  const [name, setName] = useState('');
  const [secretRef, setSecretRef] = useState('');
  const [description, setDescription] = useState('');
  const [secretValue, setSecretValue] = useState('');

  async function submit(e: FormEvent) {
    e.preventDefault();
    await onSubmit({
      scope,
      item_kind: itemKind,
      name: name.trim(),
      secret_ref: secretRef.trim(),
      description: description.trim(),
      secret_value: secretValue,
    });
    // Clear plaintext from browser memory immediately after submit.
    setSecretValue('');
  }

  return (
    <form className="form" onSubmit={(e) => void submit(e)} aria-label="새 금고 항목 등록">
      <h2>새 금고 항목 등록</h2>
      {error && (
        <p role="alert" className="form-err">
          {error}
        </p>
      )}
      <label className="field">
        <span>보관 범위</span>
        <select
          value={scope}
          onChange={(e) => setScope(e.target.value as VaultScope)}
          disabled={busy}
        >
          <option value="personal">개인 금고 (본인 전용)</option>
          <option value="org" disabled={!canManageOrgVault}>
            조직 금고 (조직 소유자 전용)
          </option>
        </select>
      </label>
      {!canManageOrgVault && (
        <p className="vlt-lock">
          <Icon name="lock" />
          <span>조직 금고 등록과 관리는 조직 소유자만 한다. 본인 전용 개인 금고만 등록할 수 있다.</span>
        </p>
      )}
      <label className="field">
        <span>항목 종류</span>
        <select value={itemKind} onChange={(e) => setItemKind(e.target.value as VaultItemKind)} disabled={busy}>
          <option value="secret">API 키·비밀값</option>
          <option value="account_pair">계정 쌍</option>
          <option value="file">보안 파일 참조</option>
        </select>
      </label>
      <label className="field">
        <span>이름</span>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="예: OpenAI 조직 API 키"
          required
          maxLength={120}
          disabled={busy}
        />
      </label>
      <label className="field">
        <span>참조 키 (secret_ref)</span>
        <input
          value={secretRef}
          onChange={(e) => setSecretRef(e.target.value)}
          placeholder="예: openai.api_key"
          required
          maxLength={100}
          disabled={busy}
        />
      </label>
      <label className="field">
        <span>설명</span>
        <input
          value={description}
          onChange={(e) => setDescription(e.target.value)}
          placeholder="용도와 만료 예정일 등 (비밀값 입력 금지)"
          maxLength={500}
          disabled={busy}
        />
      </label>
      <label className="field">
        <span>비밀값 (AES-256-GCM 암호화 저장)</span>
        <input
          type="password"
          autoComplete="new-password"
          value={secretValue}
          onChange={(e) => setSecretValue(e.target.value)}
          placeholder="등록 후 일반 화면과 감사 기록에 원문이 표시되지 않는다"
          required
          disabled={busy}
        />
      </label>
      <div className="form-actions">
        <button type="submit" className="btn-primary" disabled={busy || !name.trim() || !secretRef.trim() || !secretValue.trim()}>
          {busy ? '암호화 저장 중…' : '암호화해 등록'}
        </button>
        <button type="button" onClick={onCancel} disabled={busy}>
          취소
        </button>
      </div>
    </form>
  );
}
