// The development workspace's local server (ADE, `zm-baton ade serve`) as the app keeps it, apart from
// Electron so a test can run it with Node alone (zm-docs DEC-0281 4·5항).
//
// The app uses an ADE already running on this PC when it answers for the window's server with the token
// in the config folder. Otherwise it starts one for that server and stops it when the app quits; one it
// did not start it never stops. The token goes only to the window's own page (main.ts), never to a log.
//
// The app never ends a process itself. It starts `ade serve --until-stdin-closes` and holds the ADE's
// stdin: closing it makes the ADE close its terminals and end, and the pipe closes by itself if the
// app is killed. An ADE that does not end then is said, not killed: ending a process is allowed only
// after checking a marker on its command line (repository rule 6.3), and the app has none to check.
import { spawn as nodeSpawn, type ChildProcess } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Fetch } from './connect.js';
import { gitFreeEnv } from './project.js';

export const DEFAULT_ADE_ADDR = '127.0.0.1:18082';

/** ZM_BATON_ADE_ADDR (tests) or 127.0.0.1:18082. Only 127.0.0.1 with a port: the ADE refuses any other host (DEC-0249). */
export function adeAddr(env: NodeJS.ProcessEnv = process.env): string {
  const a = (env.ZM_BATON_ADE_ADDR ?? DEFAULT_ADE_ADDR).trim();
  const m = /^127\.0\.0\.1:(\d{1,5})$/.exec(a);
  if (!m || Number(m[1]) < 1 || Number(m[1]) > 65535) throw new Error(`ZM_BATON_ADE_ADDR는 127.0.0.1:<포트>여야 한다(지금 ${a})`);
  return a;
}

export type AdeLink = { baseUrl: string; token: string };

/** What answers at the ADE address for `origin` with `token`. */
export type Probe = 'ok' | 'token' | 'origin' | 'down' | 'other';

async function ask(f: Fetch, url: string, headers: Record<string, string>): Promise<Response | null> {
  try {
    return await f(url, { headers, signal: AbortSignal.timeout(2000) });
  } catch {
    return null;
  }
}

/** The ADE's refusal: JSON `{"error": "…(DEC-0249…)"}`, as its Origin and token checks write it. */
async function adeRefusal(res: Response): Promise<boolean> {
  const body = (await res.json().catch(() => null)) as { error?: unknown } | null;
  return typeof body?.error === 'string' && body.error.includes('DEC-0249');
}

/**
 * Asks first without the token. Only an answer the ADE gives to that (403 for a server it does not
 * allow; 401 with its CORS header for one it does) earns a second request with the token, so a
 * program that is not the ADE never receives it.
 */
export async function probe(baseUrl: string, origin: string, token: string, f: Fetch = fetch): Promise<Probe> {
  const url = `${baseUrl}/api/ade/health`;
  const bare = await ask(f, url, { Origin: origin });
  if (!bare) return 'down';
  if (bare.status === 403) return (await adeRefusal(bare)) ? 'origin' : 'other';
  if (bare.status !== 401 || bare.headers.get('access-control-allow-origin') !== origin || !(await adeRefusal(bare))) return 'other';
  if (!token) return 'token';
  const res = await ask(f, url, { Origin: origin, Authorization: `Bearer ${token}` });
  if (!res) return 'down';
  if (res.status === 401) return 'token';
  if (res.status === 403) return 'origin';
  if (res.status !== 200) return 'other';
  const body = (await res.json().catch(() => null)) as { mode?: unknown } | null;
  return body?.mode === 'local_ade' ? 'ok' : 'other';
}

type Spawn = (file: string, args: string[]) => ChildProcess;

/**
 * Starts `zm-baton ade serve`. It gets the app's environment without Git's repository-location variables
 * (gitFreeEnv): the ADE reads each registered repository from its folder, and a GIT_DIR or the like
 * would make it read another repository's worktrees under that repository's name.
 */
export const spawnAde: Spawn = (file, args) => nodeSpawn(file, args, { windowsHide: true, stdio: ['pipe', 'ignore', 'pipe'], env: gitFreeEnv() });

const defaultSpawn: Spawn = spawnAde;

const isGone = (child: ChildProcess) => child.exitCode !== null || child.signalCode !== null;

export class AdeKeeper {
  private child: ChildProcess | null = null;
  /** The server the running child was started for. */
  private childOrigin: string | null = null;
  private queue: Promise<unknown> = Promise.resolve();
  private readonly f: Fetch;
  private readonly spawn: Spawn;
  private readonly wait: (ms: number) => Promise<void>;
  private readonly close: (child: ChildProcess) => void;

  constructor(
    private readonly o: {
      dir: string;
      addr: string;
      /** The zm-baton command, looked up when needed: it may be installed while the app runs. */
      cli: () => string | null;
      fetch?: Fetch;
      spawn?: Spawn;
      wait?: (ms: number) => Promise<void>;
      /** Asks the ADE to end: closes its stdin. */
      close?: (child: ChildProcess) => void;
      /** How long to wait for a started ADE to answer. */
      startMs?: number;
    },
  ) {
    this.f = o.fetch ?? fetch;
    this.spawn = o.spawn ?? defaultSpawn;
    this.wait = o.wait ?? ((ms) => new Promise((r) => setTimeout(r, ms)));
    this.close = o.close ?? ((child) => child.stdin?.end());
  }

  get baseUrl() {
    return `http://${this.o.addr}`;
  }

  /** True while an ADE this app started is running. */
  get started() {
    return this.child !== null;
  }

  private token(): string {
    try {
      // The token file of the ADE of this config folder (`ade serve`, TokenFileName).
      return readFileSync(join(this.o.dir, 'ade-session-token'), 'utf8').trim();
    } catch {
      return '';
    }
  }

  /**
   * An ADE that answers for `origin`, started if need be. Callers run one after another, so two windows
   * asking at once never start two, and the last server asked for is the one the ADE ends up allowing.
   */
  ensure(origin: string): Promise<AdeLink> {
    const next = this.queue.then(() => this.ensureNow(origin));
    this.queue = next.catch(() => undefined);
    return next;
  }

  /**
   * The app's server changed to `origin`. Queued after every request already waiting, so an ADE one of
   * them starts for the last server is still replaced: if the ADE this app runs then is for another
   * server, it is stopped and started again for `origin`, whether or not the new page ever asks.
   */
  retarget(origin: string): Promise<void> {
    const next = this.queue.then(async () => {
      if (!this.child || this.childOrigin === origin) return;
      await this.stop();
      await this.start(origin);
    });
    this.queue = next.catch(() => undefined);
    return next;
  }

  private async ensureNow(origin: string): Promise<AdeLink> {
    const base = this.baseUrl;
    const token = this.token();
    const found = await probe(base, origin, token, this.f);
    if (found === 'ok') return { baseUrl: base, token };
    if (found === 'other') throw new Error(`${base}에서 ADE가 아닌 프로그램이 답한다. 그 포트를 쓰는 프로그램을 끄면 앱이 ADE를 켠다`);
    if (this.child) {
      // Ours, but for another server (the server was changed), with another token, or not answering: start it again.
      await this.stop();
    } else if (found === 'origin') {
      throw new Error(`이 PC에서 이미 켜져 있는 ADE(${base})가 이 서버(${origin})를 허락하지 않는다. 터미널 등에서 켠 그 ADE를 끄면 앱이 이 서버에 맞게 다시 켠다`);
    } else if (found === 'token') {
      throw new Error(`이 PC에서 이미 켜져 있는 ADE(${base})가 설정 폴더의 토큰과 다른 토큰을 쓴다. 그 ADE를 끄면 앱이 다시 켠다`);
    }
    return this.start(origin);
  }

  private async start(origin: string): Promise<AdeLink> {
    const cli = this.o.cli();
    if (!cli) throw new Error('zm-baton 명령을 찾지 못해 ADE를 켜지 못했다. zm-baton 명령을 설치한다(설치 안내의 「zm-baton 명령 설치」)');
    const base = this.baseUrl;
    const child = this.spawn(cli, ['ade', 'serve', '--addr', this.o.addr, '--allowed-origins', origin, '--until-stdin-closes']);
    let said = '';
    let ended = false;
    child.stderr?.on('data', (d: Buffer | string) => {
      said = (said + String(d)).slice(-2000);
    });
    // A pipe the ADE already left must not throw in the app.
    child.stdin?.on('error', () => undefined);
    const gone = () => {
      ended = true;
      if (this.child === child) {
        this.child = null;
        this.childOrigin = null;
      }
    };
    child.once('exit', gone);
    child.once('error', (err) => {
      said ||= err.message;
      gone();
    });
    this.child = child;
    this.childOrigin = origin;
    const until = this.o.startMs ?? 15_000;
    for (let waited = 0; waited < until; waited += 200) {
      await this.wait(200);
      if (ended) {
        // Another app or a terminal may have started one at the same moment and got the port first.
        const now = this.token();
        if (now && (await probe(base, origin, now, this.f)) === 'ok') return { baseUrl: base, token: now };
        const other = /another ADE of this config folder \(.*\) is running at (.+?); stop it first/.exec(said);
        if (other) {
          const at = /^\S+$/.test(other[1]) ? `${other[1]}에서` : '다른 포트에서';
          throw new Error(`이 PC의 같은 설정 폴더로 켠 다른 ADE가 ${at} 돌고 있어 켜지 않았다. 그 ADE를 끄면 앱이 켠다`);
        }
        if (/flag provided but not defined: -until-stdin-closes/.test(said)) {
          throw new Error('설치된 zm-baton 명령이 이 앱보다 오래되어 ADE를 켜지 못했다. zm-baton 명령을 새로 설치한다(설치 안내의 「zm-baton 명령 설치」)');
        }
        throw new Error(`ADE를 켜지 못했다: ${said.trim() || '바로 끝났다'}`);
      }
      const token = this.token();
      if (token && (await probe(base, origin, token, this.f)) === 'ok') return { baseUrl: base, token };
    }
    await this.stop();
    throw new Error(`켠 ADE가 ${Math.round(until / 1000)}초 안에 답하지 않았다${said.trim() ? `: ${said.trim()}` : ''}`);
  }

  /**
   * Stops the ADE this app started, if any: closes its stdin and waits for it to close its terminals and
   * end. One that does not end is said and still counted as started. One it did not start is left alone.
   */
  async stop() {
    const child = this.child;
    if (!child) return;
    let ended = isGone(child);
    const exited = new Promise<void>((r) => {
      if (ended) return r();
      child.once('exit', () => {
        ended = true;
        r();
      });
    });
    this.close(child);
    await Promise.race([exited, this.wait(5000)]);
    if (!ended) throw new Error(`앱이 켠 ADE(프로세스 ${child.pid ?? '?'})가 입력을 닫아도 끝나지 않는다. 작업 관리자에서 그 zm-baton을 끝낸다`);
    if (this.child === child) {
      this.child = null;
      this.childOrigin = null;
    }
  }

  /** For the app's last moment: asks the ADE this app started to end, without waiting. */
  stopNow() {
    const child = this.child;
    this.child = null;
    this.childOrigin = null;
    if (child && !isGone(child)) this.close(child);
  }
}
