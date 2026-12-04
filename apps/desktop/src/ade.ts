// The development workspace's local server (ADE, `zm-baton ade serve`) as the app keeps it, apart from
// Electron so a test can run it with Node alone (zm-docs DEC-0281 4·5항).
//
// The app uses an ADE already running on this PC when it answers for the window's server with the token
// in the config folder. Otherwise it starts one for that server and stops it when the app quits; one it
// did not start it never stops. The token goes only to the window's own page (main.ts), never to a log.
import { spawn as nodeSpawn, type ChildProcess } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Fetch } from './connect.js';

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

export async function probe(baseUrl: string, origin: string, token: string, f: Fetch = fetch): Promise<Probe> {
  let res: Response;
  try {
    res = await f(`${baseUrl}/api/ade/health`, {
      headers: { Origin: origin, Authorization: `Bearer ${token || 'none'}` },
      signal: AbortSignal.timeout(2000),
    });
  } catch {
    return 'down';
  }
  if (res.status === 401) return 'token';
  if (res.status === 403) return 'origin';
  if (res.status !== 200) return 'other';
  const body = (await res.json().catch(() => null)) as { mode?: unknown } | null;
  return body?.mode === 'local_ade' ? 'ok' : 'other';
}

type Spawn = (file: string, args: string[]) => ChildProcess;

const defaultSpawn: Spawn = (file, args) => nodeSpawn(file, args, { windowsHide: true, stdio: ['ignore', 'ignore', 'pipe'] });

/** Ends a process and, on Windows, the terminals it holds (taskkill /T); elsewhere a plain kill. */
function endTree(child: ChildProcess) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  if (process.platform === 'win32' && child.pid) {
    nodeSpawn('taskkill', ['/pid', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' }).on('error', () => child.kill());
  } else {
    child.kill();
  }
}

export class AdeKeeper {
  private child: ChildProcess | null = null;
  private queue: Promise<unknown> = Promise.resolve();
  private readonly f: Fetch;
  private readonly spawn: Spawn;
  private readonly wait: (ms: number) => Promise<void>;
  private readonly end: (child: ChildProcess) => void;

  constructor(
    private readonly o: {
      dir: string;
      addr: string;
      /** The zm-baton command, looked up when needed: it may be installed while the app runs. */
      cli: () => string | null;
      fetch?: Fetch;
      spawn?: Spawn;
      wait?: (ms: number) => Promise<void>;
      end?: (child: ChildProcess) => void;
      /** How long to wait for a started ADE to answer. */
      startMs?: number;
    },
  ) {
    this.f = o.fetch ?? fetch;
    this.spawn = o.spawn ?? defaultSpawn;
    this.wait = o.wait ?? ((ms) => new Promise((r) => setTimeout(r, ms)));
    this.end = o.end ?? endTree;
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
      return readFileSync(join(this.o.dir, 'ade-token'), 'utf8').trim();
    } catch {
      return '';
    }
  }

  /**
   * An ADE that answers for `origin`, started if need be. Callers run one after another, so two windows
   * asking at once never start two.
   */
  ensure(origin: string): Promise<AdeLink> {
    const next = this.queue.then(() => this.ensureNow(origin));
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
    const child = this.spawn(cli, ['ade', 'serve', '--addr', this.o.addr, '--allowed-origins', origin]);
    let said = '';
    let ended = false;
    child.stderr?.on('data', (d: Buffer | string) => {
      said = (said + String(d)).slice(-2000);
    });
    const gone = () => {
      ended = true;
      if (this.child === child) this.child = null;
    };
    child.once('exit', gone);
    child.once('error', (err) => {
      said ||= err.message;
      gone();
    });
    this.child = child;
    const until = this.o.startMs ?? 15_000;
    for (let waited = 0; waited < until; waited += 200) {
      await this.wait(200);
      if (ended) throw new Error(`ADE를 켜지 못했다: ${said.trim() || '바로 끝났다'}`);
      const token = this.token();
      if (token && (await probe(base, origin, token, this.f)) === 'ok') return { baseUrl: base, token };
    }
    await this.stop();
    throw new Error(`켠 ADE가 ${Math.round(until / 1000)}초 안에 답하지 않았다${said.trim() ? `: ${said.trim()}` : ''}`);
  }

  /** Stops the ADE this app started, if any, and waits briefly for it to end. One it did not start is left alone. */
  async stop() {
    const child = this.child;
    if (!child) return;
    this.child = null;
    const ended = new Promise<void>((r) => {
      if (child.exitCode !== null || child.signalCode !== null) return r();
      child.once('exit', () => r());
    });
    this.end(child);
    await Promise.race([ended, this.wait(3000)]);
  }

  /** For the app's last moment: ends the ADE this app started without waiting. */
  stopNow() {
    const child = this.child;
    this.child = null;
    if (child) this.end(child);
  }
}
