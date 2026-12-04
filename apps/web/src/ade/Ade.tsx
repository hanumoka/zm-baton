import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import {
  adeApi,
  askDesktopAde,
  desktopBridge,
  normalizeLoopbackBaseUrl,
  readStoredAdeBaseUrl,
  readStoredAdeToken,
  writeStoredAdeBaseUrl,
  writeStoredAdeToken,
  type AdeDiffResult,
  type AdeExecutorPreset,
  type AdeHealth,
  type AdeRepo,
  type AdeTerminalSummary,
  type AdeWorktree,
} from '../adeApi';
import { EmptyState } from '../ui/EmptyState';
import { DiffPane } from './DiffPane';
import { TerminalPane } from './TerminalPane';
import { WorktreeList } from './WorktreeList';

type Props = {
  /** Role gate from DEC-0093 §3: only developer/operator roles can enter the ADE workspace. */
  allowed: boolean;
  /** True while the user's roles are still loading from /api/me. */
  rolesLoading?: boolean;
  onError?: (e: unknown) => void;
  onRead?: () => void;
};

/**
 * Embedded ADE workspace (DEC-0249): talks directly to the user's local Go daemon on
 * `127.0.0.1` so the central JVM server never runs local shells, PTYs or Git worktrees.
 */
export function Ade({ allowed, rolesLoading = false, onError, onRead }: Props) {
  // Inside the zm-baton desktop app the app starts this PC's ADE and hands over its address and token
  // (DEC-0281), so nothing is typed and a stored token of an ADE since restarted is never used.
  const desktop = desktopBridge();
  const [baseUrl, setBaseUrl] = useState(() => readStoredAdeBaseUrl());
  const [token, setToken] = useState(() => readStoredAdeToken());
  const [connectedCfg, setConnectedCfg] = useState<{ baseUrl: string; token: string } | null>(() => {
    if (desktop) return null;
    const t = readStoredAdeToken();
    return t ? { baseUrl: readStoredAdeBaseUrl(), token: t } : null;
  });
  const [asking, setAsking] = useState(false);

  const [health, setHealth] = useState<AdeHealth | null>(null);
  const [repos, setRepos] = useState<AdeRepo[]>([]);
  const [selectedRepoKey, setSelectedRepoKey] = useState('');
  const [worktrees, setWorktrees] = useState<AdeWorktree[]>([]);
  const [selectedWorktreePath, setSelectedWorktreePath] = useState('');
  const [terminals, setTerminals] = useState<AdeTerminalSummary[]>([]);
  const [activeTerminalId, setActiveTerminalId] = useState('');
  const [diff, setDiff] = useState<AdeDiffResult | null>(null);
  const [selectedFile, setSelectedFile] = useState('');
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const reportError = useCallback(
    (e: unknown) => {
      const msg = e instanceof Error ? e.message : String(e);
      setErr(msg);
      onError?.(e);
    },
    [onError],
  );

  const refreshWorkspace = useCallback(
    async (
      cfg: { baseUrl: string; token: string },
      preferredRepo?: string,
      preferredWorktree?: string,
      preferredFile?: string,
      silent = false,
    ) => {
      if (!silent) setBusy(true);
      try {
        const [h, repoList, termList] = await Promise.all([
          adeApi.health(cfg),
          adeApi.repos(cfg),
          adeApi.terminals(cfg),
        ]);
        setHealth(h);
        setRepos(repoList);
        setTerminals(termList);
        setErr(null);
        onRead?.();

        const nextRepo =
          preferredRepo && repoList.some((r) => r.repo_key === preferredRepo)
            ? preferredRepo
            : repoList[0]?.repo_key ?? '';
        setSelectedRepoKey(nextRepo);

        if (nextRepo) {
          const wtList = await adeApi.worktrees(cfg, nextRepo);
          setWorktrees(wtList);
          const nextWt =
            preferredWorktree && wtList.some((w) => w.path === preferredWorktree)
              ? preferredWorktree
              : wtList[0]?.path ?? '';
          setSelectedWorktreePath(nextWt);
          if (nextWt) {
            const d = await adeApi.diff(cfg, nextRepo, nextWt, preferredFile || undefined);
            setDiff(d);
          } else {
            setDiff(null);
          }
        } else {
          setWorktrees([]);
          setSelectedWorktreePath('');
          setDiff(null);
        }

        setActiveTerminalId((cur) => (cur && termList.some((t) => t.id === cur) ? cur : termList[0]?.id ?? ''));
      } catch (e) {
        setHealth(null);
        reportError(e);
      } finally {
        if (!silent) setBusy(false);
      }
    },
    [onRead, reportError],
  );

  const askDesktop = useCallback(async () => {
    if (!desktop) return;
    setAsking(true);
    try {
      const r = await askDesktopAde(desktop);
      if ('problem' in r) {
        setConnectedCfg(null);
        setErr(r.problem);
        return;
      }
      writeStoredAdeBaseUrl(r.cfg.baseUrl);
      writeStoredAdeToken(r.cfg.token);
      setBaseUrl(r.cfg.baseUrl);
      setErr(null);
      setConnectedCfg(r.cfg);
    } finally {
      setAsking(false);
    }
  }, [desktop]);

  useEffect(() => {
    if (allowed && desktop) void askDesktop();
  }, [allowed, desktop, askDesktop]);

  const selectionRef = useRef({ repo: '', worktree: '', file: '' });
  selectionRef.current = { repo: selectedRepoKey, worktree: selectedWorktreePath, file: selectedFile };

  useEffect(() => {
    if (!allowed || !connectedCfg) return;
    void refreshWorkspace(connectedCfg, selectionRef.current.repo, selectionRef.current.worktree, selectionRef.current.file, false);
    // Keep external terminal worktree changes reflected on a gentle 5s cadence without locking buttons (A/B Rule 2).
    const id = setInterval(() => {
      void refreshWorkspace(connectedCfg, selectionRef.current.repo, selectionRef.current.worktree, selectionRef.current.file, true);
    }, 5000);
    return () => clearInterval(id);
  }, [allowed, connectedCfg, refreshWorkspace]);

  if (rolesLoading) {
    return (
      <main className="ade-page">
        <EmptyState kind="empty" title="역할을 확인하는 중">
          개발 워크스페이스 접근 권한을 확인하고 있다.
        </EmptyState>
      </main>
    );
  }

  if (!allowed) {
    return (
      <main className="ade-page">
        <EmptyState kind="empty" title="개발·운영 역할 전용 화면이다">
          비개발 직군 화면을 복잡하게 만들지 않기 위해(DEC-0093 §3) 내장 개발 워크스페이스는
          <code>assignee</code>, <code>operator</code> 또는 <code>master_admin</code> 역할을 가진 구성원에게만 열린다.
        </EmptyState>
      </main>
    );
  }

  function handleConnect(e: FormEvent) {
    e.preventDefault();
    try {
      const normalized = normalizeLoopbackBaseUrl(baseUrl);
      const cleanToken = token.trim();
      if (!cleanToken) {
        setErr('로컬 ADE 세션 토큰을 먼저 입력한다.');
        return;
      }
      writeStoredAdeBaseUrl(normalized);
      writeStoredAdeToken(cleanToken);
      setBaseUrl(normalized);
      setErr(null);
      setConnectedCfg({ baseUrl: normalized, token: cleanToken });
    } catch (ex) {
      reportError(ex);
    }
  }

  function handleDisconnect() {
    writeStoredAdeToken('');
    setToken('');
    setConnectedCfg(null);
    setHealth(null);
    setRepos([]);
    setWorktrees([]);
    setTerminals([]);
    setDiff(null);
    setErr(null);
  }

  async function handleSelectRepo(repoKey: string) {
    setSelectedRepoKey(repoKey);
    setSelectedWorktreePath('');
    setSelectedFile('');
    if (connectedCfg) await refreshWorkspace(connectedCfg, repoKey, '', '');
  }

  async function handleSelectWorktree(wtPath: string) {
    setSelectedWorktreePath(wtPath);
    setSelectedFile('');
    if (connectedCfg && selectedRepoKey) {
      try {
        const d = await adeApi.diff(connectedCfg, selectedRepoKey, wtPath);
        setDiff(d);
        setErr(null);
      } catch (e) {
        reportError(e);
      }
    }
  }

  async function handleSelectFile(filePath: string) {
    setSelectedFile(filePath);
    if (connectedCfg && selectedRepoKey && selectedWorktreePath) {
      try {
        const d = await adeApi.diff(connectedCfg, selectedRepoKey, selectedWorktreePath, filePath || undefined);
        setDiff(d);
        setErr(null);
      } catch (e) {
        reportError(e);
      }
    }
  }

  async function handleCreateWorktree(branch: string, baseRef: string) {
    if (!connectedCfg || !selectedRepoKey) return;
    try {
      const created = await adeApi.createWorktree(connectedCfg, {
        repo_key: selectedRepoKey,
        branch,
        base_ref: baseRef || undefined,
      });
      await refreshWorkspace(connectedCfg, selectedRepoKey, created.path, '');
    } catch (e) {
      reportError(e);
    }
  }

  async function handleRemoveWorktree(wtPath: string) {
    if (!connectedCfg || !selectedRepoKey) return;
    try {
      await adeApi.removeWorktree(connectedCfg, { repo_key: selectedRepoKey, worktree_path: wtPath });
      await refreshWorkspace(connectedCfg, selectedRepoKey, '', '');
    } catch (e) {
      reportError(e);
    }
  }

  async function handleStartTerminal(preset: AdeExecutorPreset) {
    if (!connectedCfg || !selectedRepoKey || !selectedWorktreePath) return;
    try {
      const created = await adeApi.createTerminal(connectedCfg, {
        repo_key: selectedRepoKey,
        worktree_path: selectedWorktreePath,
        preset,
      });
      setTerminals((prev) => [...prev, created]);
      setActiveTerminalId(created.id);
      setErr(null);
    } catch (e) {
      reportError(e);
    }
  }

  async function handleSendInput(id: string, data: string) {
    if (!connectedCfg) return;
    try {
      await adeApi.sendInput(connectedCfg, id, data);
    } catch (e) {
      reportError(e);
    }
  }

  async function handleCloseTerminal(id: string) {
    if (!connectedCfg) return;
    try {
      await adeApi.closeTerminal(connectedCfg, id);
      await refreshWorkspace(connectedCfg, selectedRepoKey, selectedWorktreePath, selectedFile);
    } catch (e) {
      reportError(e);
    }
  }

  const connected = health !== null && connectedCfg !== null;

  return (
    <main className="ade-page">
      <header className="ade-header">
        <div>
          <h1>개발 워크스페이스</h1>
          <p className="ade-sub">
            로컬 Go 에이전트(127.0.0.1)로 Worktree·AI 터미널·Diff를 다루고, 외부 터미널과 같은 정본 상태를 공유한다.
          </p>
        </div>
        <div className="ade-status-row">
          <span className="ade-badge">
            {connected ? `로컬 연결됨 · ${health.os}/${health.arch}` : '로컬 에이전트 미연결'}
          </span>
          {connected && (
            <button type="button" className="btn sm" onClick={handleDisconnect}>
              연결 끊기
            </button>
          )}
        </div>
      </header>

      {err && (
        <div role="alert" className="ade-alert">
          {err}
        </div>
      )}

      {!connected ? (
        <section className="ade-connect-card" aria-label="로컬 Go 에이전트 연결">
          <h2>로컬 Go 에이전트에 연결한다</h2>
          {desktop ? (
            <>
              <p>
                내장 ADE는 코어 서버가 아니라 이 PC의 로컬 Go 에이전트(<code>127.0.0.1</code>)에서만 실행된다. 데스크톱 앱이 이 화면을 열 때
                ADE를 켜고 저절로 연결한다. 연결하지 못하면 그 이유가 위에 나온다. 이유를 해결한 뒤 「앱에서 다시 연결」을 누른다.
              </p>
              <p className="ade-sub">
                저장소가 없으면 앱 메뉴 「zm-baton → 프로젝트 폴더 더하기…」로 폴더를 더한다.
              </p>
              <button type="button" className="btn primary" onClick={() => void askDesktop()} disabled={asking}>
                {asking ? '앱이 ADE를 켜는 중...' : '앱에서 다시 연결'}
              </button>
            </>
          ) : (
            <>
              <p>
                내장 ADE는 코어 서버가 아니라 개발자 PC의 로컬 Go 에이전트(<code>127.0.0.1</code>)에서만 실행된다.
                아래 명령을 로컬 터미널에서 실행한 뒤 안내된 토큰 파일(<code>ade-session-token</code>)의 값을 붙여 넣는다.
              </p>
              <pre className="ade-cmd-hint">zm-baton ade serve --addr 127.0.0.1:18082</pre>
            </>
          )}
          {/* Inside the app the app connects: no form, so nothing to type or tab into (DEC-0281). */}
          {!desktop && (
          <form className="ade-connect-form" onSubmit={handleConnect}>
            <div className="ade-field">
              <label htmlFor="ade-base-url">로컬 에이전트 주소 (127.0.0.1 전용)</label>
              <input
                id="ade-base-url"
                value={baseUrl}
                onChange={(e) => setBaseUrl(e.target.value)}
                placeholder="http://127.0.0.1:18082"
                autoComplete="off"
                spellCheck={false}
              />
            </div>
            <div className="ade-field">
              <label htmlFor="ade-session-token">세션 토큰</label>
              <input
                id="ade-session-token"
                type="password"
                value={token}
                onChange={(e) => setToken(e.target.value)}
                placeholder="ade-session-token 파일의 토큰 값"
                autoComplete="off"
              />
            </div>
            <button type="submit" className="btn primary" disabled={busy}>
              {busy ? '연결 확인 중...' : '연결'}
            </button>
          </form>
          )}
        </section>
      ) : (
        <div className="ade-grid">
          <WorktreeList
            repos={repos}
            selectedRepoKey={selectedRepoKey}
            onSelectRepo={(rk) => void handleSelectRepo(rk)}
            worktrees={worktrees}
            selectedWorktreePath={selectedWorktreePath}
            onSelectWorktree={(p) => void handleSelectWorktree(p)}
            onRefresh={() => void refreshWorkspace(connectedCfg, selectedRepoKey, selectedWorktreePath, selectedFile)}
            onCreateWorktree={handleCreateWorktree}
            onRemoveWorktree={handleRemoveWorktree}
            busy={busy}
          />
          <TerminalPane
            cfg={connectedCfg}
            selectedRepoKey={selectedRepoKey}
            selectedWorktreePath={selectedWorktreePath}
            terminals={terminals}
            activeTerminalId={activeTerminalId}
            onSelectTerminal={setActiveTerminalId}
            onStartTerminal={handleStartTerminal}
            onSendInput={handleSendInput}
            onCloseTerminal={handleCloseTerminal}
            onTerminalExit={() => void refreshWorkspace(connectedCfg, selectedRepoKey, selectedWorktreePath, selectedFile)}
            busy={busy}
          />
          <DiffPane
            diff={diff}
            selectedFile={selectedFile}
            onSelectFile={(p) => void handleSelectFile(p)}
            onRefresh={() => void refreshWorkspace(connectedCfg, selectedRepoKey, selectedWorktreePath, selectedFile)}
            busy={busy}
          />
        </div>
      )}
    </main>
  );
}
