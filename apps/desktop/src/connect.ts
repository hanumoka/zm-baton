// The desktop app's own setup, apart from Electron so a test can run it with Node alone:
// which server to show, and this PC's device token once a person signs in (zm-docs DEC-0278).
//
// The device token goes into the same config.json the zm-baton command, the hooks and the
// connector read (apps/agent/internal/session/state.go), so connecting in the app is the same as
// `zm-baton login`. The token is never shown, logged or sent to the window.
import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

/** config.json, as the zm-baton command writes it. */
export type DeviceConfig = { server: string; device_id: string; device_token?: string };

/** desktop.json: what only the app keeps. */
export type DesktopSettings = { server?: string };

export type Fetch = typeof fetch;

/** The zm-baton config folder: ZM_BATON_HOME, else <the OS's config folder>/zm-baton, as the command finds it. */
export function configDir(appData: string, env: NodeJS.ProcessEnv = process.env): string {
  return env.ZM_BATON_HOME || join(appData, 'zm-baton');
}

function readJson<T>(file: string): T | null {
  try {
    return JSON.parse(readFileSync(file, 'utf8').replace(/^﻿/, '')) as T;
  } catch {
    return null;
  }
}

/** Writes through a temporary file and a rename, readable by the owner only where the OS keeps modes. */
function writeJson(dir: string, name: string, value: object) {
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const tmp = join(dir, `.${name}.tmp-${process.pid}`);
  writeFileSync(tmp, JSON.stringify(value, null, 2), { mode: 0o600 });
  try {
    renameSync(tmp, join(dir, name));
  } catch (err) {
    rmSync(tmp, { force: true });
    throw err;
  }
}

export const readDeviceConfig = (dir: string) => readJson<DeviceConfig>(join(dir, 'config.json'));
export const readSettings = (dir: string) => readJson<DesktopSettings>(join(dir, 'desktop.json')) ?? {};
export const saveSettings = (dir: string, s: DesktopSettings) => writeJson(dir, 'desktop.json', s);

/**
 * A server address as a person types it: `127.0.0.1:18081` means `http://127.0.0.1:18081`. Only http
 * and https, with no user name, query or fragment (they could carry a secret into a log). The answer is
 * the origin, which is also how config.json names a server.
 */
export function normalizeServer(input: string): string {
  let text = input.trim();
  if (text === '') throw new Error('서버 주소를 넣는다');
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(text)) text = 'http://' + text;
  let url: URL;
  try {
    url = new URL(text);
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

export type ConnectResult = 'not-signed-in' | 'already' | 'connected' | 'rekeyed';

/**
 * Connects this PC as a device of the person signed in to the window, in order:
 *  1. Asks the server who is signed in, with the window's sign-in cookie. Nobody: nothing to do yet.
 *  2. A saved token for this server that the server still takes: nothing to do.
 *  3. A saved device of this server without a working token: asks a new token for that device (it
 *     keeps its id and repositories). If the server does not know it, or it is someone else's, goes on.
 *  4. Registers a new device in the person's name.
 * Steps 3-4 send the cookie and the sign-in's CSRF token, as the Web screen would, and follow no
 * redirect. The token is written to config.json and returned to nobody.
 */
export async function connectDevice(o: { server: string; cookie: string; dir: string; name: string; os: string; fetch?: Fetch }): Promise<ConnectResult> {
  const f = o.fetch ?? fetch;
  const person = { Cookie: o.cookie, Accept: 'application/json' };
  const state = (await (await call(f, `${o.server}/api/auth/state`, { headers: person })).json()) as {
    mode?: string;
    person?: { id: string } | null;
    csrf_token?: string | null;
  };
  const local = state.mode === 'local';
  if (!local && (!state.person || !state.csrf_token)) return 'not-signed-in';
  const saved = readDeviceConfig(o.dir);
  const mine = saved && saved.server.replace(/\/+$/, '') === o.server ? saved : null;
  if (mine?.device_token) {
    const self = await call(f, `${o.server}/api/devices/self`, { headers: { Authorization: `Bearer ${mine.device_token}`, Accept: 'application/json' } });
    if (self.ok) return 'already';
  }
  const send = { ...person, 'Content-Type': 'application/json', ...(state.csrf_token ? { 'X-CSRF-Token': state.csrf_token } : {}) };
  if (mine?.device_id) {
    const res = await call(f, `${o.server}/api/devices/${encodeURIComponent(mine.device_id)}/token`, { method: 'POST', headers: send });
    if (res.ok) {
      const got = (await res.json()) as { device_id: string; device_token: string };
      writeJson(o.dir, 'config.json', { server: o.server, device_id: got.device_id, device_token: got.device_token });
      return 'rekeyed';
    }
    if (![403, 404, 405].includes(res.status)) throw new Error(`기기 토큰을 받지 못했다(HTTP ${res.status})`);
  }
  const res = await call(f, `${o.server}/api/devices`, { method: 'POST', headers: send, body: JSON.stringify({ name: o.name, os: o.os }) });
  if (res.status !== 201) throw new Error(`이 PC를 기기로 등록하지 못했다(HTTP ${res.status})`);
  const got = (await res.json()) as { device_id: string; device_token: string };
  writeJson(o.dir, 'config.json', { server: o.server, device_id: got.device_id, device_token: got.device_token });
  return 'connected';
}

/** The OS name as the zm-baton command sends it (Go's runtime.GOOS). */
export function osName(platform: NodeJS.Platform = process.platform): string {
  return platform === 'win32' ? 'windows' : platform;
}
