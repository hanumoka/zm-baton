import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import { canAccessAde } from './ade/access';
import { Ade } from './ade/Ade';
import { DiffPane } from './ade/DiffPane';
import { TerminalPane } from './ade/TerminalPane';
import { WorktreeList } from './ade/WorktreeList';
import { buildAdeWebSocketUrl, buildAdeWsSubprotocol, normalizeLoopbackBaseUrl } from './adeApi';
import { Sidebar } from './shell/Sidebar';
import { TabBar } from './shell/TabBar';
import { commandTarget, matchScreen } from './shell/screens';

describe('embedded ADE role gate (DEC-0093 §3)', () => {
  it('hides ADE from non-developer roles and fail-closes when roles are missing', () => {
    expect(canAccessAde(null)).toBe(false);
    expect(canAccessAde(undefined)).toBe(false);
    expect(canAccessAde([])).toBe(false);
    expect(canAccessAde(['requester'])).toBe(false);
    expect(canAccessAde(['requester', 'reviewer', 'approver'])).toBe(false);
    expect(canAccessAde(['assignee'])).toBe(true);
    expect(canAccessAde(['operator'])).toBe(true);
    expect(canAccessAde(['master_admin'])).toBe(true);
  });

  it('omits #ade from sidebar, tabbar and command bar for non-developer users and shows it only when allowed', () => {
    const nonDevSide = renderToStaticMarkup(
      <Sidebar current="inbox" counts={{}} open={true} onToggle={() => {}} permission="default" onAskPermission={() => {}} showAde={false} />,
    );
    expect(nonDevSide).not.toContain('href="#ade"');
    expect(nonDevSide).not.toContain('개발 워크스페이스');

    const devSide = renderToStaticMarkup(
      <Sidebar current="ade" counts={{}} open={true} onToggle={() => {}} permission="default" onAskPermission={() => {}} showAde={true} />,
    );
    expect(devSide).toContain('href="#ade"');
    expect(devSide).toContain('개발 워크스페이스');

    const nonDevTab = renderToStaticMarkup(
      <TabBar current="inbox" counts={{}} permission="default" onAskPermission={() => {}} showAde={false} />,
    );
    expect(nonDevTab).not.toContain('href="#ade"');

    expect(matchScreen('ade', false)).toBeNull();
    expect(commandTarget('>ade', true, false)).toBeNull();
    expect(matchScreen('ade', true)?.id).toBe('ade');
    expect(commandTarget('>워크스페이스', true, true)?.id).toBe('ade');
  });

  it('locks the #ade screen when a non-developer navigates directly by hash', () => {
    const html = renderToStaticMarkup(<Ade allowed={false} />);
    expect(html).toContain('개발·운영 역할 전용 화면이다');
    expect(html).toContain('master_admin');
    expect(html).not.toContain('zm-baton ade serve');
  });

  it('shows the local Go agent connection guide when allowed but not yet connected', () => {
    const html = renderToStaticMarkup(<Ade allowed={true} />);
    expect(html).toContain('로컬 Go 에이전트에 연결한다');
    expect(html).toContain('zm-baton ade serve --addr 127.0.0.1:18082');
    expect(html).toContain('ade-token');
  });
});

describe('embedded ADE security and loopback URL rules (DEC-0249)', () => {
  it('allows only http://127.0.0.1 and rejects LAN, localhost, external hosts, userinfo and query strings', () => {
    expect(normalizeLoopbackBaseUrl('')).toBe('http://127.0.0.1:18082');
    expect(normalizeLoopbackBaseUrl('http://127.0.0.1:18082/')).toBe('http://127.0.0.1:18082');
    expect(() => normalizeLoopbackBaseUrl('http://0.0.0.0:18082')).toThrow();
    expect(() => normalizeLoopbackBaseUrl('http://192.168.0.10:18082')).toThrow();
    expect(() => normalizeLoopbackBaseUrl('http://localhost:18082')).toThrow();
    expect(() => normalizeLoopbackBaseUrl('https://evil.example')).toThrow();
    expect(() => normalizeLoopbackBaseUrl('http://user:pass@127.0.0.1:18082')).toThrow();
    expect(() => normalizeLoopbackBaseUrl('http://127.0.0.1:18082?token=leak')).toThrow();
  });

  it('keeps WebSocket URLs free of tokens and passes the token in RFC 6455 subprotocol format', () => {
    const wsUrl = buildAdeWebSocketUrl('http://127.0.0.1:18082', 'term_1');
    expect(wsUrl).toBe('ws://127.0.0.1:18082/ws/ade/terminals/term_1');
    expect(wsUrl).not.toContain('token');

    expect(buildAdeWsSubprotocol('abc123')).toBe('zm-baton-ade.abc123');
    expect(() => buildAdeWsSubprotocol('')).toThrow();
    expect(() => buildAdeWsSubprotocol('bad token')).toThrow();
  });
});

describe('embedded ADE three-column panes', () => {
  it('renders worktree list, multi-tab terminal pane with session ID, and diff pane', () => {
    const wtHtml = renderToStaticMarkup(
      <WorktreeList
        repos={[{ repo_key: 'zm-baton', name: 'zm-baton' }]}
        selectedRepoKey="zm-baton"
        onSelectRepo={() => {}}
        worktrees={[
          { path: '/repo', head: '1234567890', branch: 'main', bare: false, detached: false, locked: false, is_main: true, repo_key: 'zm-baton' },
          { path: '/repo-wt', head: 'abcdef1234', branch: 'work/slice-4', bare: false, detached: false, locked: false, is_main: false, repo_key: 'zm-baton' },
        ]}
        selectedWorktreePath="/repo-wt"
        onSelectWorktree={() => {}}
        onRefresh={() => {}}
        onCreateWorktree={async () => {}}
        onRemoveWorktree={async () => {}}
        busy={false}
      />,
    );
    expect(wtHtml).toContain('메인 체크아웃');
    expect(wtHtml).toContain('work/slice-4');
    expect(wtHtml).toContain('새 Worktree 만들기');

    const termHtml = renderToStaticMarkup(
      <TerminalPane
        cfg={{ baseUrl: 'http://127.0.0.1:18082', token: 'tok' }}
        selectedRepoKey="zm-baton"
        selectedWorktreePath="/repo-wt"
        terminals={[
          {
            id: 'term_1',
            ade_session_id: 'ade_ses_42',
            repo_key: 'zm-baton',
            worktree_path: '/repo-wt',
            preset: 'claude',
            title: 'claude · work/slice-4',
            pid: 1234,
            running: true,
            created_at: '2026-12-02T00:00:00Z',
          },
        ]}
        activeTerminalId="term_1"
        onSelectTerminal={() => {}}
        onStartTerminal={async () => {}}
        onSendInput={async () => {}}
        onCloseTerminal={async () => {}}
        onTerminalExit={() => {}}
        busy={false}
      />,
    );
    expect(termHtml).toContain('ade_ses_42');
    expect(termHtml).toContain('href="#sessions"');
    expect(termHtml).toContain('href="#inbox"');
    expect(termHtml).toContain('Ctrl+C');

    const diffHtml = renderToStaticMarkup(
      <DiffPane
        diff={{
          worktree_path: '/repo-wt',
          files: [{ path: 'README.md', status: 'M', untracked: false }],
          diff: '@@ -1 +1 @@\n-old\n+new\n',
          truncated: false,
        }}
        selectedFile=""
        onSelectFile={() => {}}
        onRefresh={() => {}}
        busy={false}
      />,
    );
    expect(diffHtml).toContain('README.md');
    expect(diffHtml).toContain('+new');
  });
});
