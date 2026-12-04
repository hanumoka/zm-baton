/**
 * Client for the local Go ADE daemon (`zm-baton ade serve`, DEC-0249).
 *
 * Security invariants:
 * - Only `http://127.0.0.1:<port>` is accepted so the local session token is never sent off-host.
 * - HTTP calls authenticate with `Authorization: Bearer <token>` (never URL query strings).
 * - WebSocket connections authenticate with `Sec-WebSocket-Protocol: zm-baton-ade.<token>`.
 * - Session tokens are kept in `sessionStorage` only so closing the browser tab clears them.
 */

export const DEFAULT_ADE_BASE_URL = 'http://127.0.0.1:18082';
export const ADE_TOKEN_STORAGE_KEY = 'zm_baton_ade_token';
export const ADE_BASE_STORAGE_KEY = 'zm_baton_ade_base_url';
export const ADE_WS_SUBPROTOCOL_PREFIX = 'zm-baton-ade.';

export type AdeHealth = {
  ok: boolean;
  mode: string;
  os: string;
  arch: string;
};

export type AdeRepo = {
  repo_key: string;
  name: string;
};

export type AdeWorktree = {
  path: string;
  head: string;
  branch: string;
  bare: boolean;
  detached: boolean;
  locked: boolean;
  is_main: boolean;
  repo_key: string;
  repo_name?: string;
};

export type AdeChangedFile = {
  path: string;
  status: string;
  untracked: boolean;
};

export type AdeDiffResult = {
  worktree_path: string;
  files: AdeChangedFile[];
  selected_file?: string;
  diff: string;
  truncated: boolean;
};

export type AdeExecutorPreset = 'shell' | 'claude' | 'codex';

export type AdeTerminalSummary = {
  id: string;
  ade_session_id: string;
  repo_key: string;
  worktree_path: string;
  preset: AdeExecutorPreset | string;
  title: string;
  pid: number;
  running: boolean;
  created_at: string;
};

/**
 * Validates and normalises a local ADE daemon base URL.
 * Refuses anything other than `http://127.0.0.1[:port]` with no userinfo, query or fragment.
 */
export function normalizeLoopbackBaseUrl(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return DEFAULT_ADE_BASE_URL;
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw new Error('로컬 ADE 주소 형식이 올바르지 않다 (예: http://127.0.0.1:18082)');
  }
  if (parsed.protocol !== 'http:') {
    throw new Error('로컬 ADE 주소는 http://127.0.0.1:<포트>만 허용한다');
  }
  if (parsed.hostname !== '127.0.0.1') {
    throw new Error('보안 정책상 127.0.0.1 루프백 주소만 연결할 수 있다');
  }
  if (parsed.username !== '' || parsed.password !== '' || parsed.search !== '' || parsed.hash !== '') {
    throw new Error('로컬 ADE 주소에 자격 증명이나 쿼리를 넣을 수 없다');
  }
  const port = parsed.port ? `:${parsed.port}` : '';
  return `http://127.0.0.1${port}`;
}

/** Builds a WebSocket URL on 127.0.0.1 without placing any token in the URL. */
export function buildAdeWebSocketUrl(baseUrl: string, terminalId: string): string {
  const safeBase = normalizeLoopbackBaseUrl(baseUrl);
  const wsBase = safeBase.replace(/^http:/, 'ws:');
  return `${wsBase}/ws/ade/terminals/${encodeURIComponent(terminalId)}`;
}

/** Builds the RFC 6455 subprotocol header value carrying the session token. */
export function buildAdeWsSubprotocol(token: string): string {
  const cleaned = token.trim();
  if (!cleaned || /\s/.test(cleaned)) {
    throw new Error('유효한 로컬 ADE 세션 토큰이 필요하다');
  }
  return `${ADE_WS_SUBPROTOCOL_PREFIX}${cleaned}`;
}

export function readStoredAdeToken(): string {
  try {
    return typeof sessionStorage === 'undefined' ? '' : (sessionStorage.getItem(ADE_TOKEN_STORAGE_KEY) ?? '');
  } catch {
    return '';
  }
}

export function writeStoredAdeToken(token: string): void {
  try {
    if (typeof sessionStorage === 'undefined') return;
    if (token.trim() === '') sessionStorage.removeItem(ADE_TOKEN_STORAGE_KEY);
    else sessionStorage.setItem(ADE_TOKEN_STORAGE_KEY, token.trim());
  } catch {
    // ignore storage errors in restricted contexts
  }
}

export function readStoredAdeBaseUrl(): string {
  try {
    if (typeof sessionStorage === 'undefined') return DEFAULT_ADE_BASE_URL;
    const raw = sessionStorage.getItem(ADE_BASE_STORAGE_KEY);
    return raw ? normalizeLoopbackBaseUrl(raw) : DEFAULT_ADE_BASE_URL;
  } catch {
    return DEFAULT_ADE_BASE_URL;
  }
}

export function writeStoredAdeBaseUrl(baseUrl: string): void {
  try {
    if (typeof sessionStorage === 'undefined') return;
    sessionStorage.setItem(ADE_BASE_STORAGE_KEY, normalizeLoopbackBaseUrl(baseUrl));
  } catch {
    // ignore storage errors
  }
}

export type AdeClientConfig = {
  baseUrl: string;
  token: string;
};

async function adeFetch<T>(cfg: AdeClientConfig, method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const safeBase = normalizeLoopbackBaseUrl(cfg.baseUrl);
  const token = cfg.token.trim();
  if (!token) {
    throw new Error('로컬 ADE 세션 토큰을 먼저 입력한다');
  }
  const headers: Record<string, string> = {
    Authorization: `Bearer ${token}`,
  };
  if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
  }
  let res: Response;
  try {
    res = await fetch(`${safeBase}${path}`, {
      method,
      headers,
      body: body !== undefined ? JSON.stringify(body) : undefined,
      signal,
    });
  } catch {
    throw new Error(
      desktopBridge()
        ? '로컬 Go 에이전트(127.0.0.1)에 연결할 수 없다. 「앱에서 다시 연결」을 누르면 앱이 ADE를 다시 켠다'
        : '로컬 Go 에이전트(127.0.0.1)에 연결할 수 없다. 터미널에서 `zm-baton ade serve`가 켜져 있는지 확인한다',
    );
  }
  const text = await res.text();
  let parsed: Record<string, unknown> = {};
  if (text) {
    try {
      parsed = JSON.parse(text) as Record<string, unknown>;
    } catch {
      parsed = {};
    }
  }
  if (!res.ok) {
    const serverMsg = typeof parsed.error === 'string' && parsed.error.trim() !== '' ? parsed.error : `HTTP ${res.status}`;
    if (res.status === 401) throw new Error(`세션 토큰 인증에 실패했다: ${serverMsg}`);
    if (res.status === 403) throw new Error(`허용되지 않은 Origin 요청이다: ${serverMsg}`);
    throw new Error(serverMsg);
  }
  return parsed as T;
}

export const adeApi = {
  health: (cfg: AdeClientConfig, signal?: AbortSignal) => adeFetch<AdeHealth>(cfg, 'GET', '/api/ade/health', undefined, signal),
  repos: async (cfg: AdeClientConfig, signal?: AbortSignal) => {
    const res = await adeFetch<{ repos: AdeRepo[] }>(cfg, 'GET', '/api/ade/repos', undefined, signal);
    return res.repos ?? [];
  },
  worktrees: async (cfg: AdeClientConfig, repoKey: string, signal?: AbortSignal) => {
    const res = await adeFetch<{ worktrees: AdeWorktree[] }>(
      cfg,
      'GET',
      `/api/ade/worktrees?repo_key=${encodeURIComponent(repoKey)}`,
      undefined,
      signal,
    );
    return res.worktrees ?? [];
  },
  createWorktree: (cfg: AdeClientConfig, req: { repo_key: string; branch: string; base_ref?: string }) =>
    adeFetch<AdeWorktree>(cfg, 'POST', '/api/ade/worktrees/create', req),
  removeWorktree: (cfg: AdeClientConfig, req: { repo_key: string; worktree_path: string; force?: boolean }) =>
    adeFetch<{ removed: boolean }>(cfg, 'POST', '/api/ade/worktrees/remove', req),
  diff: (cfg: AdeClientConfig, repoKey: string, worktreePath: string, filePath?: string, signal?: AbortSignal) => {
    const params = new URLSearchParams({ repo_key: repoKey, worktree_path: worktreePath });
    if (filePath) params.set('file', filePath);
    return adeFetch<AdeDiffResult>(cfg, 'GET', `/api/ade/diff?${params.toString()}`, undefined, signal);
  },
  terminals: async (cfg: AdeClientConfig, signal?: AbortSignal) => {
    const res = await adeFetch<{ terminals: AdeTerminalSummary[] }>(cfg, 'GET', '/api/ade/terminals', undefined, signal);
    return res.terminals ?? [];
  },
  createTerminal: (
    cfg: AdeClientConfig,
    req: { repo_key: string; worktree_path: string; preset: AdeExecutorPreset; title?: string; cols?: number; rows?: number },
  ) => adeFetch<AdeTerminalSummary>(cfg, 'POST', '/api/ade/terminals', req),
  sendInput: (cfg: AdeClientConfig, id: string, data: string) =>
    adeFetch<{ ok: boolean }>(cfg, 'POST', `/api/ade/terminals/${encodeURIComponent(id)}/input`, { data }),
  resizeTerminal: (cfg: AdeClientConfig, id: string, cols: number, rows: number) =>
    adeFetch<{ ok: boolean }>(cfg, 'POST', `/api/ade/terminals/${encodeURIComponent(id)}/resize`, { cols, rows }),
  closeTerminal: (cfg: AdeClientConfig, id: string) =>
    adeFetch<{ closed: boolean }>(cfg, 'POST', `/api/ade/terminals/${encodeURIComponent(id)}/close`, {}),
};

/**
 * What the zm-baton desktop app offers its own window (apps/desktop/src/server-preload.ts, zm-docs
 * DEC-0281): this PC's ADE, started by the app if need be. A browser has none.
 */
export type DesktopBridge = {
  ade: () => Promise<{ baseUrl: string; token: string } | { problem: string } | null>;
};

export function desktopBridge(scope: unknown = globalThis): DesktopBridge | null {
  const b = (scope as { zmBatonDesktop?: unknown } | null)?.zmBatonDesktop as Partial<DesktopBridge> | undefined;
  return b && typeof b.ade === 'function' ? (b as DesktopBridge) : null;
}

/**
 * Asks the desktop app for the ADE. The answer is held to the same rules as a typed one: a 127.0.0.1
 * address and a token without spaces, else it is refused.
 */
export async function askDesktopAde(bridge: DesktopBridge): Promise<{ cfg: AdeClientConfig } | { problem: string }> {
  let r: Awaited<ReturnType<DesktopBridge['ade']>>;
  try {
    r = await bridge.ade();
  } catch (e) {
    return { problem: `앱에 ADE를 묻지 못했다: ${e instanceof Error ? e.message : String(e)}` };
  }
  if (!r) return { problem: '앱이 이 화면에 ADE를 알려 주지 않았다. 앱 창에서 다시 연다' };
  if ('problem' in r) return { problem: String(r.problem) };
  try {
    const baseUrl = normalizeLoopbackBaseUrl(String(r.baseUrl));
    const token = String(r.token).trim();
    if (!token || /\s/.test(token)) return { problem: '앱이 알려 준 ADE 토큰이 올바르지 않다' };
    return { cfg: { baseUrl, token } };
  } catch (e) {
    return { problem: e instanceof Error ? e.message : String(e) };
  }
}
