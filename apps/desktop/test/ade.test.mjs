// The app's ADE keeping without Electron (zm-docs DEC-0281 4·5항): a fake ADE behind a fake fetch, fake processes.
import assert from 'node:assert/strict';
import { EventEmitter, once } from 'node:events';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, describe, test } from 'node:test';
import { AdeKeeper, adeAddr, probe, spawnAde } from '../dist/ade.js';

const dirs = [];
after(() => dirs.forEach((d) => rmSync(d, { recursive: true, force: true })));

const A = 'http://127.0.0.1:18081';
const B = 'http://127.0.0.1:18091';

/** What the real ADE answers (local_server.go serveWithSecurity): Origin first, then the token. */
function adeAnswer(up, headers) {
  const refuse = (status, error, more = {}) => new Response(JSON.stringify({ error }), { status, headers: { 'Content-Type': 'application/json', ...more } });
  if (headers.Origin !== up.origin) return refuse(403, '허용되지 않은 Origin 요청을 차단했다(DEC-0249 CSWSH 방어)');
  if (headers.Authorization !== `Bearer ${up.token}`) return refuse(401, '로컬 ADE 세션 토큰이 없거나 일치하지 않는다(DEC-0249)', { 'Access-Control-Allow-Origin': headers.Origin });
  return new Response(JSON.stringify({ ok: true, mode: 'local_ade' }), { status: 200, headers: { 'Access-Control-Allow-Origin': headers.Origin } });
}

/**
 * One PC: what listens at the ADE address (`up`: its allowed origin and token, or `{ kind: 'other' }`),
 * the token file, and every process the keeper started. A started process comes up on the next wait
 * unless told to die. `ends`: how a started ADE reacts to its stdin closing ('closes' or 'hangs').
 * While `s.gate` is a promise, every look at the port waits for it.
 */
function pc({ up = null, fileToken = null, dies = null, ends = 'closes' } = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'zmb-ade-'));
  dirs.push(dir);
  const s = { up, spawned: [], closed: [], seen: [], dies, gate: null };
  const writeToken = (t) => writeFileSync(join(dir, 'ade-session-token'), `${t}\n`);
  if (fileToken) writeToken(fileToken);
  const fetch = async (url, init) => {
    assert.equal(url, 'http://127.0.0.1:18082/api/ade/health');
    s.seen.push(init.headers);
    if (s.gate) await s.gate;
    if (!s.up) throw new TypeError('fetch failed');
    if (s.up.kind === 'other') return new Response('<html>', { status: 200 });
    return adeAnswer(s.up, init.headers);
  };
  let pending = null;
  const spawn = (file, args) => {
    const child = new EventEmitter();
    child.stderr = new EventEmitter();
    child.exitCode = null;
    child.signalCode = null;
    child.pid = 1000 + s.spawned.length;
    s.spawned.push({ file, args, child });
    pending = { child, origin: args[args.indexOf('--allowed-origins') + 1], token: `t${s.spawned.length}` };
    return child;
  };
  const exit = (child) => {
    if (s.up?.child === child) s.up = null;
    child.exitCode = 0;
    child.emit('exit', 0);
  };
  const wait = async () => {
    if (!pending) return;
    const p = pending;
    pending = null;
    if (typeof s.dies === 'function') s.dies(p);
    if (s.dies) {
      p.child.stderr.emit('data', typeof s.dies === 'string' ? s.dies : 'listen tcp 127.0.0.1:18082: bind: address already in use');
      p.child.exitCode = 1;
      p.child.emit('exit', 1);
      return;
    }
    writeToken(p.token);
    s.up = { origin: p.origin, token: p.token, child: p.child };
  };
  const close = (child) => {
    s.closed.push(child.pid);
    if (ends === 'closes') exit(child);
  };
  const keeper = new AdeKeeper({ dir, addr: '127.0.0.1:18082', cli: () => 'C:\\zm\\zm-baton.exe', fetch, spawn, wait, close, startMs: 2000 });
  return { s, keeper, dir, writeToken };
}

describe('adeAddr', () => {
  test('127.0.0.1 with a port only', () => {
    assert.equal(adeAddr({}), '127.0.0.1:18082');
    assert.equal(adeAddr({ ZM_BATON_ADE_ADDR: '127.0.0.1:18092' }), '127.0.0.1:18092');
    assert.throws(() => adeAddr({ ZM_BATON_ADE_ADDR: '0.0.0.0:18082' }), /127\.0\.0\.1/);
    assert.throws(() => adeAddr({ ZM_BATON_ADE_ADDR: 'localhost:18082' }), /127\.0\.0\.1/);
  });
});

describe('probe', () => {
  const base = 'http://127.0.0.1:18082';
  const ade = (up) => async (_url, init) => adeAnswer(up, init.headers);
  test('tells apart a working ADE, a wrong token, a refused server and nothing', async () => {
    assert.equal(await probe(base, A, 't', ade({ origin: A, token: 't' })), 'ok');
    assert.equal(await probe(base, A, 'x', ade({ origin: A, token: 't' })), 'token');
    assert.equal(await probe(base, A, '', ade({ origin: A, token: 't' })), 'token');
    assert.equal(await probe(base, B, 't', ade({ origin: A, token: 't' })), 'origin');
    assert.equal(await probe(base, A, 't', async () => Promise.reject(new TypeError('fetch failed'))), 'down');
  });
  test('a program that is not the ADE never gets the token', async () => {
    for (const answer of [
      () => new Response('<html>', { status: 200 }),
      () => new Response('{}', { status: 401 }),
      () => new Response('{"error":"no"}', { status: 401, headers: { 'Access-Control-Allow-Origin': A } }),
      () => new Response('{}', { status: 403 }),
      () => new Response('{}', { status: 500 }),
    ]) {
      const seen = [];
      const f = async (_url, init) => (seen.push(init.headers), answer());
      assert.equal(await probe(base, A, 'secret', f), 'other');
      assert.equal(seen.length, 1);
      assert.equal(seen[0].Authorization, undefined);
    }
  });
});

describe('AdeKeeper', () => {
  test('an ADE already running for this server is used as it is, and never stopped', async () => {
    const { s, keeper } = pc({ up: { origin: A, token: 'ext' }, fileToken: 'ext' });
    assert.deepEqual(await keeper.ensure(A), { baseUrl: 'http://127.0.0.1:18082', token: 'ext' });
    assert.equal(s.spawned.length, 0);
    keeper.stopNow();
    assert.deepEqual(s.closed, []);
  });

  test('the ADE it starts gets no Git variable that points at another repository', async () => {
    const keep = { GIT_DIR: process.env.GIT_DIR, GIT_WORK_TREE: process.env.GIT_WORK_TREE };
    process.env.GIT_DIR = 'elsewhere';
    process.env.GIT_WORK_TREE = 'elsewhere-tree';
    try {
      const child = spawnAde(process.execPath, ['-e', 'process.stderr.write(JSON.stringify([process.env.GIT_DIR ?? null, process.env.GIT_WORK_TREE ?? null, !!process.env.PATH]))']);
      let said = '';
      child.stderr.on('data', (d) => (said += d));
      child.stdin.end();
      await once(child, 'close');
      assert.deepEqual(JSON.parse(said), [null, null, true]);
    } finally {
      for (const [k, v] of Object.entries(keep)) {
        if (v === undefined) delete process.env[k];
        else process.env[k] = v;
      }
    }
  });

  test('none running: it starts one for this server only, tied to its stdin, and gives its new token', async () => {
    const { s, keeper } = pc({ fileToken: 'old' });
    assert.deepEqual(await keeper.ensure(A), { baseUrl: 'http://127.0.0.1:18082', token: 't1' });
    assert.deepEqual(s.spawned[0].args, ['ade', 'serve', '--addr', '127.0.0.1:18082', '--allowed-origins', A, '--until-stdin-closes']);
    assert.equal(s.spawned[0].file, 'C:\\zm\\zm-baton.exe');
    assert.equal(keeper.started, true);
  });

  test('two asking at once start one', async () => {
    const { s, keeper } = pc();
    const [x, y] = await Promise.all([keeper.ensure(A), keeper.ensure(A)]);
    assert.equal(s.spawned.length, 1);
    assert.deepEqual(x, y);
  });

  test('its own ADE, after a server change, is ended by closing its stdin and started again for the new server', async () => {
    const { s, keeper } = pc();
    await keeper.ensure(A);
    assert.deepEqual(await keeper.ensure(B), { baseUrl: 'http://127.0.0.1:18082', token: 't2' });
    assert.deepEqual(s.closed, [1000]);
    assert.equal(s.spawned[1].args[5], B);
  });

  test('a server change while a start for the last server is under way: that ADE is replaced, even if the new page never asks', async () => {
    let release;
    const { s, keeper } = pc();
    s.gate = new Promise((r) => (release = r));
    const forA = keeper.ensure(A); // still looking at the port
    const moved = keeper.retarget(B); // the server changes meanwhile
    s.gate = null;
    release();
    await forA; // main.ts drops this answer: its window is gone
    await moved;
    assert.deepEqual(s.spawned.map((x) => x.args[5]), [A, B]);
    assert.deepEqual(s.closed, [1000]);
    assert.equal(s.up.origin, B);
    assert.equal(keeper.started, true);
  });

  test('a server change changes nothing with no ADE of its own, or with one already for that server', async () => {
    const ext = pc({ up: { origin: A, token: 'ext' }, fileToken: 'ext' });
    await ext.keeper.ensure(A);
    await ext.keeper.retarget(B);
    assert.equal(ext.s.spawned.length, 0);
    assert.deepEqual(ext.s.closed, []);
    const own = pc();
    await own.keeper.ensure(B);
    await own.keeper.retarget(B);
    assert.equal(own.s.spawned.length, 1);
    assert.deepEqual(own.s.closed, []);
  });

  test('an ADE someone else started for another server is left running and said', async () => {
    const { s, keeper } = pc({ up: { origin: A, token: 'ext' }, fileToken: 'ext' });
    await assert.rejects(keeper.ensure(B), /이 서버\(http:\/\/127\.0\.0\.1:18091\)를 허락하지 않는다/);
    assert.equal(s.spawned.length, 0);
    assert.deepEqual(s.closed, []);
  });

  test('an ADE someone else started with another token is left running and said', async () => {
    const { s, keeper } = pc({ up: { origin: A, token: 'ext' }, fileToken: 'other' });
    await assert.rejects(keeper.ensure(A), /다른 토큰/);
    assert.equal(s.spawned.length, 0);
  });

  test('something else on the port is said, nothing started, and the token not sent', async () => {
    const { s, keeper } = pc({ up: { kind: 'other' }, fileToken: 'secret' });
    await assert.rejects(keeper.ensure(A), /ADE가 아닌 프로그램/);
    assert.equal(s.spawned.length, 0);
    assert.ok(s.seen.every((h) => h.Authorization === undefined));
  });

  test('a start that ends at once says what it printed', async () => {
    const { keeper } = pc({ dies: 'listen tcp 127.0.0.1:18082: bind: address already in use' });
    await assert.rejects(keeper.ensure(A), /ADE를 켜지 못했다: listen tcp 127\.0\.0\.1:18082: bind: address already in use/);
    assert.equal(keeper.started, false);
  });

  test('another ADE of the same config folder on another port is said, and its token file kept', async () => {
    const { keeper } = pc({ dies: 'zm-baton: another ADE of this config folder (C:\\home) is running at 127.0.0.1:18083; stop it first, or its token file would be replaced' });
    await assert.rejects(keeper.ensure(A), /같은 설정 폴더로 켠 다른 ADE가 127\.0\.0\.1:18083에서 돌고 있어/);
  });

  test('a zm-baton command older than the app is said as such', async () => {
    const { keeper } = pc({ dies: 'flag provided but not defined: -until-stdin-closes\nUsage of ade serve:' });
    await assert.rejects(keeper.ensure(A), /zm-baton 명령이 이 앱보다 오래되어/);
  });

  test('another starter that got the port first: its ADE is used', async () => {
    const { s, keeper, writeToken } = pc({
      dies: (p) => {
        // At the same moment someone else's `ade serve` took the port and wrote its token.
        writeToken('theirs');
        s.up = { origin: p.origin, token: 'theirs' };
      },
    });
    assert.deepEqual(await keeper.ensure(A), { baseUrl: 'http://127.0.0.1:18082', token: 'theirs' });
    assert.equal(keeper.started, false);
  });

  test('no zm-baton command: said, nothing started', async () => {
    const bareDir = mkdtempSync(join(tmpdir(), 'zmb-ade-'));
    dirs.push(bareDir);
    const bare = new AdeKeeper({ dir: bareDir, addr: '127.0.0.1:18082', cli: () => null, fetch: async () => Promise.reject(new TypeError('down')) });
    await assert.rejects(bare.ensure(A), /zm-baton 명령을 찾지 못해/);
  });

  test('stopNow only closes the stdin of the one it started', async () => {
    const { s, keeper } = pc();
    await keeper.ensure(A);
    keeper.stopNow();
    assert.deepEqual(s.closed, [1000]);
    assert.equal(keeper.started, false);
  });

  test('an ADE that does not end when its stdin closes is said, never killed, and still counted as started', async () => {
    const { s, keeper } = pc({ ends: 'hangs' });
    await keeper.ensure(A);
    await assert.rejects(keeper.stop(), /입력을 닫아도 끝나지 않는다/);
    assert.deepEqual(s.closed, [1000]);
    assert.equal(keeper.started, true);
    assert.equal(s.spawned[0].child.exitCode, null);
  });
});
