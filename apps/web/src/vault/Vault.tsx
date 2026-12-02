import { useRef, useState } from 'react';
import { useNarrow } from '../shell/useNarrow';
import { DetailPane } from '../ui/DetailPane';
import { EmptyState } from '../ui/EmptyState';
import { RowSkeleton } from '../ui/Group';
import { ListPane } from '../ui/ListPane';
import { focusRow } from '../ui/rowKeys';
import { usePoll } from '../usePoll';
import { vaultApi, type CreateVaultItemPayload, type VaultItemDetail, type VaultListResponse } from '../vaultApi';
import { VaultDetail } from './VaultDetail';
import { VaultForm } from './VaultForm';
import { VaultList } from './VaultList';

type Props = {
  onError: (e: unknown) => void;
  onRead: () => void;
};

const errMsg = (e: unknown) => (e instanceof Error ? e.message : String(e));

/**
 * Built-in AES-256-GCM vault screen (DEC-0247, TSK-034 Slice 1).
 * Shows metadata, encrypted version history, status transitions (active/retired/revoked)
 * and owner/security-staff permission locks without ever keeping plaintext in normal views.
 */
export function Vault({ onError, onRead }: Props) {
  const narrow = useNarrow();
  const [data, setData] = useState<VaultListResponse | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [detail, setDetail] = useState<VaultItemDetail | null>(null);
  const [creating, setCreating] = useState(false);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [refresh, setRefresh] = useState(0);
  const root = useRef<HTMLDivElement>(null);

  usePoll(
    async (alive, signal) => {
      const res = await vaultApi.list(signal);
      if (!alive()) return;
      setData(res);
      if (selected === null && res.items.length > 0) setSelected(res.items[0].id);
      onRead();
    },
    10000,
    [refresh],
    onError,
  );

  usePoll(
    async (alive, signal) => {
      if (selected === null || creating) return;
      const res = await vaultApi.detail(selected, signal);
      if (alive()) setDetail(res);
    },
    10000,
    [selected, creating, refresh],
    onError,
  );

  async function handleCreate(payload: CreateVaultItemPayload) {
    setBusy(true);
    setActionError(null);
    try {
      const created = await vaultApi.create(payload);
      setCreating(false);
      setSelected(created.id);
      setRefresh((r) => r + 1);
    } catch (e) {
      setActionError(errMsg(e));
    } finally {
      setBusy(false);
    }
  }

  async function handleRotate(id: string, secretValue: string) {
    setBusy(true);
    setActionError(null);
    try {
      await vaultApi.rotate(id, secretValue);
      setRefresh((r) => r + 1);
    } catch (e) {
      setActionError(errMsg(e));
    } finally {
      setBusy(false);
    }
  }

  async function handleRetire(id: string) {
    setBusy(true);
    setActionError(null);
    try {
      await vaultApi.retire(id);
      setRefresh((r) => r + 1);
    } catch (e) {
      setActionError(errMsg(e));
    } finally {
      setBusy(false);
    }
  }

  async function handleRevoke(id: string, reason: string) {
    setBusy(true);
    setActionError(null);
    try {
      await vaultApi.revoke(id, reason);
      setRefresh((r) => r + 1);
    } catch (e) {
      setActionError(errMsg(e));
    } finally {
      setBusy(false);
    }
  }

  const items = data?.items ?? [];
  const order = items.map((i) => i.id);

  function select(id: string) {
    setCreating(false);
    setActionError(null);
    setSelected(id);
  }

  function open(id: string) {
    select(id);
    if (narrow) setSheetOpen(true);
  }

  return (
    <div className="panes" ref={root}>
      <ListPane
        title="금고 목록"
        head={{ base: '금고', count: data === null ? null : items.length, narrowed: false }}
        by="최근 변경순"
        order={order}
        onSelect={select}
        onOpen={open}
        action={
          <button
            type="button"
            className="btn-primary"
            onClick={() => {
              setActionError(null);
              setCreating(true);
              if (narrow) setSheetOpen(true);
            }}
          >
            새 항목 등록
          </button>
        }
      >
        {data === null ? (
          <RowSkeleton rows={3} />
        ) : items.length === 0 ? (
          <EmptyState kind="unused" title="등록된 금고 항목이 없다">
            상용·로컬 LLM API 키와 검색 API 키를 AES-256-GCM 봉투 암호화로 저장한다.
          </EmptyState>
        ) : (
          <VaultList items={items} selected={selected} onSelect={open} />
        )}
      </ListPane>
      <DetailPane
        narrow={narrow}
        open={sheetOpen}
        label="금고 항목 상세"
        sheetTitle={creating ? '새 금고 항목 등록' : (detail?.item.name ?? '금고 상세')}
        onClose={() => {
          setSheetOpen(false);
          setCreating(false);
        }}
        onBack={() => {
          if (selected) focusRow(root.current, selected);
        }}
      >
        {creating ? (
          <VaultForm
            canManageOrgVault={data?.can_manage_org_vault ?? false}
            busy={busy}
            error={actionError}
            onSubmit={handleCreate}
            onCancel={() => {
              setCreating(false);
              setActionError(null);
              if (narrow) setSheetOpen(false);
            }}
          />
        ) : detail ? (
          <VaultDetail
            detail={detail}
            busy={busy}
            actionError={actionError}
            onRotate={handleRotate}
            onRetire={handleRetire}
            onRevoke={handleRevoke}
          />
        ) : (
          <EmptyState kind="empty" title="금고 항목을 고른다">
            왼쪽에서 항목을 선택하면 판본 이력과 상태 전환을 볼 수 있다.
          </EmptyState>
        )}
      </DetailPane>
    </div>
  );
}
