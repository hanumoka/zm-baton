// The desktop app's own setup, apart from Electron so a test can run it with Node alone:
// which server to show, and this PC's device token once a person signs in (zm-docs DEC-0278).
//
// The device token goes into the same config.json the zm-baton command, the hooks and the
// connector read (apps/agent/internal/session/state.go), so connecting in the app is the same as
// `zm-baton login`. The token is never shown, logged or sent to the window.
import { randomBytes } from 'node:crypto';
import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

/** config.json, as the zm-baton command writes it. */
export type DeviceConfig = { server: string; device_id: string; device_token?: string };

/** desktop.json: what only the app keeps. Keys this version does not know are kept as they are. */
export type DesktopSettings = { server?: string; [key: string]: unknown };

export type Fetch = typeof fetch;

/** The zm-baton config folder: ZM_BATON_HOME, else <the OS's config folder>/zm-baton, as the command finds it. */
export function configDir(appData: string, env: NodeJS.ProcessEnv = process.env): string {
  return env.ZM_BATON_HOME || join(appData, 'zm-baton');
}

const MISSING = Symbol('no file');

/**
 * The file's JSON, or MISSING only when there is no file (a file holding `null` is not missing). Any
 * other failure is thrown, naming the file and the kind of failure but never its contents, which may
 * hold a token.
 */
function readJson(file: string): unknown {
  let t: string;
  try {
    t = readFileSync(file, 'utf8');
  } catch (err) {
    const code = (err as NodeJS.ErrnoException).code;
    if (code === 'ENOENT') return MISSING;
    throw new Error(`${file}을(를) 읽지 못했다(${code ?? 'error'})`);
  }
  try {
    return JSON.parse(t.replace(/^\uFEFF/, ''));
  } catch {
    throw new Error(`${file}이(가) JSON이 아니다`);
  }
}

/**
 * Writes through a temporary file of its own and a rename, readable by the owner only where the OS
 * keeps modes. A failed write leaves no temporary file behind.
 */
function writeJson(dir: string, name: string, value: object) {
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const tmp = join(dir, `.${name}.${randomBytes(6).toString('hex')}.tmp`);
  try {
    writeFileSync(tmp, JSON.stringify(value, null, 2), { mode: 0o600, flag: 'wx' });
    renameSync(tmp, join(dir, name));
  } catch (err) {
    // EEXIST: the name was someone else's file, never made here; leave it.
    if ((err as NodeJS.ErrnoException).code !== 'EEXIST') rmSync(tmp, { force: true });
    throw err;
  }
}

const text = (v: unknown): v is string => typeof v === 'string' && v.trim() !== '';

/**
 * config.json, or null when there is none. A file that cannot be read, or is not in the command's
 * shape, is an error: the app leaves it as it is and says so.
 */
export function readDeviceConfig(dir: string): DeviceConfig | null {
  const file = join(dir, 'config.json');
  let v: unknown;
  try {
    v = readJson(file);
  } catch (err) {
    throw new Error(`설정 파일을 쓸 수 없다: ${err instanceof Error ? err.message : String(err)}. 그 파일은 그대로 두었다`);
  }
  if (v === MISSING) return null;
  const c = (v ?? {}) as Partial<DeviceConfig>;
  if (typeof v !== 'object' || v === null || Array.isArray(v) || !text(c.server) || !text(c.device_id) || (c.device_token !== undefined && typeof c.device_token !== 'string')) {
    throw new Error(`설정 파일의 모양이 zm-baton 명령의 것과 다르다(${file}). 그 파일은 그대로 두었다`);
  }
  return c as DeviceConfig;
}

/**
 * desktop.json as it is, so saving a new server keeps every other key; a `server` that is not a string
 * counts as none. A file it cannot read is as if none was chosen.
 */
export function readSettings(dir: string): DesktopSettings {
  try {
    const v = readJson(join(dir, 'desktop.json'));
    if (v === MISSING || typeof v !== 'object' || v === null || Array.isArray(v)) return {};
    const settings = { ...(v as DesktopSettings) };
    if (typeof settings.server !== 'string') delete settings.server;
    return settings;
  } catch {
    return {};
  }
}
export const saveSettings = (dir: string, s: DesktopSettings) => writeJson(dir, 'desktop.json', s);

/**
 * A server address as a person types it: `127.0.0.1:18081` means `http://127.0.0.1:18081`. Only http
 * and https, with no user name, query or fragment (they could carry a secret into a log). The answer is
 * the origin, which is also how config.json names a server.
 */
export function normalizeServer(input: string): string {
  let t = input.trim();
  if (t === '') throw new Error('서버 주소를 넣는다');
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(t)) t = 'http://' + t;
  let url: URL;
  try {
    url = new URL(t);
  } catch {
    throw new Error('서버 주소의 모양이 아니다. 예: http://127.0.0.1:18081');
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') throw new Error('http:// 또는 https:// 주소만 쓴다');
  if (url.username || url.password || url.search || url.hash) throw new Error('주소에 사용자 이름, ? 뒤, # 뒤를 넣지 않는다');
  if (url.pathname !== '/' && url.pathname !== '') throw new Error('서버 주소만 넣는다(경로 없이). 예: http://127.0.0.1:18081');
  return url.origin;
}

async function call(f: Fetch, url: string, init: RequestInit = {}, seconds = 10): Promise<Response> {
  return f(url, { ...init, redirect: 'error', signal: AbortSignal.timeout(seconds * 1000) });
}

/** Checks that a zm-baton server answers there, and says in a person's words why not. */
export async function probeServer(server: string, f: Fetch = fetch): Promise<{ mode: string }> {
  let res: Response;
  try {
    res = await call(f, `${server}/api/auth/state`, { headers: { Accept: 'application/json' } }, 5);
  } catch {
    throw new Error('이 주소에서 답이 없다. 서버가 떠 있는지, 주소와 포트가 맞는지 확인한다');
  }
  const body = (await res.json().catch(() => null)) as { mode?: unknown } | null;
  if (!res.ok || typeof body?.mode !== 'string') throw new Error('답은 왔지만 zm-baton 서버가 아니다. 주소와 포트를 확인한다');
  return { mode: body.mode };
}

/** Who is signed in to the window, as the server says: null when nobody is. */
export type SignIn = { mode: string; person: string; csrf: string | null };

/**
 * Asks the server who the window's sign-in cookie belongs to. An answer that is not the server's sign-in
 * state (an error page, a failure) is an error, not 「nobody」, so the app can say it once.
 */
export async function readSignIn(server: string, cookie: string, f: Fetch = fetch): Promise<SignIn | null> {
  const res = await call(f, `${server}/api/auth/state`, { headers: { Cookie: cookie, Accept: 'application/json' } });
  const body = (await res.json().catch(() => null)) as { mode?: unknown; person?: { id?: unknown } | null; csrf_token?: unknown } | null;
  if (!res.ok || typeof body?.mode !== 'string') throw new Error(`로그인 상태를 읽지 못했다(HTTP ${res.status})`);
  const person = body.person?.id;
  const csrf = typeof body.csrf_token === 'string' && body.csrf_token !== '' ? body.csrf_token : null;
  if (!text(person)) return null;
  // In required mode a change needs the sign-in's CSRF token; without one nobody is really signed in.
  if (body.mode !== 'local' && !csrf) return null;
  return { mode: body.mode, person, csrf };
}

export type ConnectResult = 'not-signed-in' | 'already' | 'connected' | 'rekeyed' | 'stale';

/** A device the server issued, checked before it replaces anything on disk. */
async function issued(res: Response, what: string): Promise<{ device_id: string; device_token: string }> {
  const got = (await res.json().catch(() => null)) as { device_id?: unknown; device_token?: unknown } | null;
  if (!text(got?.device_id) || !text(got?.device_token)) throw new Error(`서버가 ${what} 기기 번호나 토큰을 주지 않았다. 설정 파일은 그대로 두었다`);
  return { device_id: got.device_id, device_token: got.device_token };
}

/**
 * Connects this PC as a device of the person signed in to the window, in order:
 *  1. Asks the server who is signed in, with the window's sign-in cookie. Nobody: nothing to do yet.
 *  2. Reads config.json. One that cannot be read is left alone and the step fails.
 *  3. A saved token of this server: asks the server whose device it is. If it is this person's and the
 *     saved device, nothing to do. A token the server refuses (401) goes on; any other failure stops
 *     here, so a server's passing trouble never replaces a token that still works.
 *  4. A saved device of this server that is not known to be someone else's, without a working token:
 *     asks a new token for it (it keeps its id and repositories). If the server does not know it, or it
 *     is someone else's, goes on.
 *  5. Registers a new device in the person's name.
 * Steps 4-5 send the cookie and the sign-in's CSRF token, as the Web screen would, and follow no
 * redirect. The token is written to config.json and returned to nobody.
 *
 * `who` is the sign-in already read, if any. `current` is asked before every request that changes
 * something on the server and right before config.json is written: once it says no (the window that
 * asked is gone), nothing more is sent or written and the result is 'stale'. The caller runs one connect
 * at a time (main.ts), so a connect that is no longer current never overlaps one that is.
 */
export async function connectDevice(o: {
  server: string;
  cookie: string;
  dir: string;
  name: string;
  os: string;
  fetch?: Fetch;
  who?: SignIn | null;
  current?: () => boolean;
}): Promise<{ result: ConnectResult; person: string | null }> {
  const f = o.fetch ?? fetch;
  const who = o.who === undefined ? await readSignIn(o.server, o.cookie, f) : o.who;
  if (!who) return { result: 'not-signed-in', person: null };
  const done = (result: ConnectResult) => ({ result, person: who.person });
  const gone = () => !!o.current && !o.current();
  const keep = (got: { device_id: string; device_token: string }, result: ConnectResult) => {
    if (gone()) return done('stale');
    writeJson(o.dir, 'config.json', { server: o.server, ...got });
    return done(result);
  };
  const saved = readDeviceConfig(o.dir);
  const mine = saved && saved.server.replace(/\/+$/, '') === o.server ? saved : null;
  let someoneElses = false;
  if (mine?.device_token) {
    const self = await call(f, `${o.server}/api/devices/self`, { headers: { Authorization: `Bearer ${mine.device_token}`, Accept: 'application/json' } });
    if (self.ok) {
      const body = (await self.json().catch(() => null)) as { device_id?: unknown; user_id?: unknown } | null;
      // Only an answer naming both the saved device and its owner decides anything. One naming another
      // device contradicts the saved file, whoever it says owns it. Either way: change nothing.
      if (!text(body?.device_id) || !text(body?.user_id) || body.device_id !== mine.device_id) {
        throw new Error('서버가 저장된 기기 토큰을 알 수 없는 모양으로 확인했다. 설정 파일은 그대로 두었다');
      }
      if (body.user_id === who.person) return done('already');
      someoneElses = true;
    } else if (self.status !== 401) {
      throw new Error(`저장된 기기 토큰을 확인하지 못했다(HTTP ${self.status}). 설정 파일은 그대로 두었다`);
    }
  }
  const send = { Cookie: o.cookie, Accept: 'application/json', 'Content-Type': 'application/json', ...(who.csrf ? { 'X-CSRF-Token': who.csrf } : {}) };
  if (mine?.device_id && !someoneElses) {
    if (gone()) return done('stale');
    const res = await call(f, `${o.server}/api/devices/${encodeURIComponent(mine.device_id)}/token`, { method: 'POST', headers: send });
    if (res.ok) {
      return keep(await issued(res, '새 토큰을 받은'), 'rekeyed');
    }
    if (![403, 404, 405].includes(res.status)) throw new Error(`기기 토큰을 받지 못했다(HTTP ${res.status}). 설정 파일은 그대로 두었다`);
  }
  if (gone()) return done('stale');
  const res = await call(f, `${o.server}/api/devices`, { method: 'POST', headers: send, body: JSON.stringify({ name: o.name, os: o.os }) });
  if (res.status !== 201) throw new Error(`이 PC를 기기로 등록하지 못했다(HTTP ${res.status}). 설정 파일은 그대로 두었다`);
  return keep(await issued(res, '등록한'), 'connected');
}

/** The OS name as the zm-baton command sends it (Go's runtime.GOOS). */
export function osName(platform: NodeJS.Platform = process.platform): string {
  return platform === 'win32' ? 'windows' : platform;
}
