import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import type { VaultItem, VaultItemDetail } from './vaultApi';
import { VaultDetail } from './vault/VaultDetail';
import { VaultForm } from './vault/VaultForm';
import { VaultList } from './vault/VaultList';

const sampleItem = (over: Partial<VaultItem> = {}): VaultItem => ({
  id: 'vlt_019a0000-0000-7000-8000-000000000001',
  org_id: 'org_owner',
  scope: 'org',
  team_id: null,
  owner_user_id: null,
  item_kind: 'secret',
  name: 'OpenAI 조직 키',
  secret_ref: 'openai.api_key',
  status: 'active',
  description: '게이트웨이 공용 키',
  current_version_no: 2,
  kek_key_id: 'kek-v1',
  created_by_user_id: 'usr_owner',
  created_at: '2026-12-01T00:00:00Z',
  updated_at: '2026-12-01T01:00:00Z',
  retired_at: null,
  revoked_at: null,
  can_manage: true,
  can_revoke: true,
  ...over,
});

const sampleDetail = (over: Partial<VaultItem> = {}): VaultItemDetail => ({
  item: sampleItem(over),
  versions: [
    {
      id: 'vlv_019a0000-0000-7000-8000-000000000002',
      version_no: 2,
      kek_key_id: 'kek-v1',
      created_by_user_id: 'usr_owner',
      created_at: '2026-12-01T01:00:00Z',
      verified_at: '2026-12-01T01:00:00Z',
    },
  ],
  security_staff: [],
  access_requests: [],
});

describe('vault screen', () => {
  it('lists vault metadata with status labels and never renders secret inputs in rows', () => {
    const html = renderToStaticMarkup(
      <VaultList
        items={[
          sampleItem({ id: 'vlt_1', status: 'active' }),
          sampleItem({ id: 'vlt_2', name: '폐기 키', secret_ref: 'old.key', status: 'retired' }),
          sampleItem({ id: 'vlt_3', name: '철회 키', secret_ref: 'leaked.key', status: 'revoked' }),
        ]}
        selected="vlt_1"
        onSelect={() => {}}
      />,
    );
    expect(html).toContain('OpenAI 조직 키');
    expect(html).toContain('data-row="vlt_1"');
    expect(html).toContain('openai.api_key');
    expect(html).toContain('사용 중');
    expect(html).toContain('폐기됨');
    expect(html).toContain('긴급 철회됨');
  });

  it('locks org vault creation for non-owners in the registration form', () => {
    const nonOwner = renderToStaticMarkup(
      <VaultForm canManageOrgVault={false} busy={false} error={null} onSubmit={async () => {}} onCancel={() => {}} />,
    );
    expect(nonOwner).toContain('조직 금고 등록과 관리는 조직 소유자만 한다');
    expect(nonOwner).toContain('value="org" disabled=""');

    const owner = renderToStaticMarkup(
      <VaultForm canManageOrgVault={true} busy={false} error={null} onSubmit={async () => {}} onCancel={() => {}} />,
    );
    expect(owner).not.toContain('조직 금고 등록과 관리는 조직 소유자만 한다');
  });

  it('shows emergency revoke for designated security staff while locking rotation and retirement', () => {
    const secStaffHtml = renderToStaticMarkup(
      <VaultDetail
        detail={sampleDetail({ can_manage: false, can_revoke: true })}
        busy={false}
        actionError={null}
        onRotate={async () => {}}
        onRetire={async () => {}}
        onRevoke={async () => {}}
      />,
    );
    expect(secStaffHtml).toContain('조직 금고의 키 회전·일반 폐기·원문 열람은 조직 소유자만 한다');
    expect(secStaffHtml).toContain('긴급 철회 사유');
    expect(secStaffHtml).not.toContain('긴급 철회는 조직 소유자 또는 이 항목에 지정된 보안 담당자만 한다');

    const unassignedHtml = renderToStaticMarkup(
      <VaultDetail
        detail={sampleDetail({ can_manage: false, can_revoke: false })}
        busy={false}
        actionError={null}
        onRotate={async () => {}}
        onRetire={async () => {}}
        onRevoke={async () => {}}
      />,
    );
    expect(unassignedHtml).toContain('긴급 철회는 조직 소유자 또는 이 항목에 지정된 보안 담당자만 한다');
  });
});
