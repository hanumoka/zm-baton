import { useRef, useState } from 'react';
import {
  gatewayApi,
  type CreateLlmEndpointPayload,
  type CreateSearchProviderPayload,
  type LlmEndpointListResponse,
  type LlmUsageSummary,
  type SearchProviderListResponse,
} from '../gatewayApi';
import { useNarrow } from '../shell/useNarrow';
import { DetailPane } from '../ui/DetailPane';
import { EmptyState } from '../ui/EmptyState';
import { RowSkeleton } from '../ui/Group';
import { ListPane } from '../ui/ListPane';
import { focusRow } from '../ui/rowKeys';
import { usePoll } from '../usePoll';
import { GatewayDetail } from './GatewayDetail';
import { GatewayForm } from './GatewayForm';
import { GatewayList, type GatewayRowItem } from './GatewayList';

type Props = {
  onError: (e: unknown) => void;
  onRead: () => void;
};

const errMsg = (e: unknown) => (e instanceof Error ? e.message : String(e));

/**
 * Built-in LLM & lightweight web search gateway screen (V18, DEC-0247, TSK-034 Slice 2).
 */
export function Gateway({ onError, onRead }: Props) {
  const narrow = useNarrow();
  const [endpoints, setEndpoints] = useState<LlmEndpointListResponse | null>(null);
  const [searches, setSearches] = useState<SearchProviderListResponse | null>(null);
  const [usage, setUsage] = useState<LlmUsageSummary | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [refresh, setRefresh] = useState(0);
  const root = useRef<HTMLDivElement>(null);

  usePoll(
    async (alive, signal) => {
      const [epRes, spRes, usageRes] = await Promise.all([
        gatewayApi.listEndpoints(signal),
        gatewayApi.listSearchProviders(signal),
        gatewayApi.usage(signal),
      ]);
      if (!alive()) return;
      setEndpoints(epRes);
      setSearches(spRes);
      setUsage(usageRes);
      if (selected === null) {
        const first = epRes.items[0]?.id ?? spRes.items[0]?.id ?? null;
        if (first) setSelected(first);
      }
      onRead();
    },
    10000,
    [refresh],
    onError,
  );

  const items: GatewayRowItem[] = [
    ...(endpoints?.items ?? []).map((endpoint) => ({ kind: 'llm' as const, id: endpoint.id, endpoint })),
    ...(searches?.items ?? []).map((provider) => ({ kind: 'search' as const, id: provider.id, provider })),
  ];
  const order = items.map((i) => i.id);
  const current = items.find((i) => i.id === selected) ?? null;
  const canManageGateway = endpoints?.can_manage_gateway ?? false;

  function select(id: string) {
    setCreating(false);
    setActionError(null);
    setSelected(id);
  }

  function open(id: string) {
    select(id);
    if (narrow) setSheetOpen(true);
  }

  async function handleCreateLlm(payload: CreateLlmEndpointPayload) {
    setBusy(true);
    setActionError(null);
    try {
      const created = await gatewayApi.createEndpoint(payload);
      setCreating(false);
      setSelected(created.id);
      setRefresh((r) => r + 1);
    } catch (e) {
      setActionError(errMsg(e));
    } finally {
      setBusy(false);
    }
  }

  async function handleCreateSearch(payload: CreateSearchProviderPayload) {
    setBusy(true);
    setActionError(null);
    try {
      const created = await gatewayApi.createSearchProvider(payload);
      setCreating(false);
      setSelected(created.id);
      setRefresh((r) => r + 1);
    } catch (e) {
      setActionError(errMsg(e));
    } finally {
      setBusy(false);
    }
  }

  async function handleToggleLlm(id: string, enabled: boolean) {
    setBusy(true);
    setActionError(null);
    try {
      await gatewayApi.toggleEndpoint(id, enabled);
      setRefresh((r) => r + 1);
    } catch (e) {
      setActionError(errMsg(e));
    } finally {
      setBusy(false);
    }
  }

  async function handleToggleSearch(id: string, enabled: boolean) {
    setBusy(true);
    setActionError(null);
    try {
      await gatewayApi.toggleSearchProvider(id, enabled);
      setRefresh((r) => r + 1);
    } catch (e) {
      setActionError(errMsg(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="panes" ref={root}>
      <ListPane
        title="LLM·검색 게이트웨이 목록"
        head={{ base: '게이트웨이', count: endpoints === null ? null : items.length, narrowed: false }}
        by="종류·활성순"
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
            새 공급자 등록
          </button>
        }
      >
        {endpoints === null ? (
          <RowSkeleton rows={3} />
        ) : items.length === 0 ? (
          <EmptyState kind="unused" title="등록된 LLM·검색 게이트웨이가 없다">
            상용 LLM API, 사내 허용 CIDR 로컬 LLM, 경량 웹 검색 공급자를 등록해 사용한다.
          </EmptyState>
        ) : (
          <GatewayList items={items} selected={selected} onSelect={open} />
        )}
      </ListPane>
      <DetailPane
        narrow={narrow}
        open={sheetOpen}
        label="게이트웨이 상세"
        sheetTitle={creating ? '새 게이트웨이 등록' : '게이트웨이 상세'}
        onClose={() => {
          setSheetOpen(false);
          setCreating(false);
        }}
        onBack={() => {
          if (selected) focusRow(root.current, selected);
        }}
      >
        {creating ? (
          <GatewayForm
            canManageGateway={canManageGateway}
            busy={busy}
            error={actionError}
            onCreateLlm={handleCreateLlm}
            onCreateSearch={handleCreateSearch}
            onCancel={() => {
              setCreating(false);
              setActionError(null);
              if (narrow) setSheetOpen(false);
            }}
          />
        ) : current ? (
          <GatewayDetail
            item={current}
            canManageGateway={canManageGateway}
            usage={usage}
            busy={busy}
            actionError={actionError}
            onToggleLlm={handleToggleLlm}
            onToggleSearch={handleToggleSearch}
          />
        ) : (
          <EmptyState kind="empty" title="공급자를 고른다">
            왼쪽에서 LLM 엔드포인트나 웹 검색 공급자를 선택하면 연결 정보와 사용량을 볼 수 있다.
          </EmptyState>
        )}
      </DetailPane>
    </div>
  );
}
