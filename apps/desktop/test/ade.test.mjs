// The app's ADE keeping without Electron (zm-docs DEC-0281 4·5항): a fake ADE behind a fake fetch, fake processes.
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, describe, test } from 'node:test';
import { AdeKeeper, adeAddr, probe } from '../dist/ade.js';

const dirs = [];
after(() => dirs.forEach((d) => rmSync(d, { recursive: true, force: true })));

const A = 'http://127.0.0.1:18081';
const B = 'http://127.0.0.1:18091';

/**
 * One PC: what listens at the ADE address (`up`: its allowed origin and token, or null), the token file,
 * and every process the keeper started. A started process comes up on the next wait unless told to die.
 */
function pc({ up = null, fileToken = null, dies = null } = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'zmb-ade-'));
  dirs.push(dir);
  const s = { up, spawned: [], ended: [], dies };
  const writeToken = (t) => writeFileSync(join(dir, 'ade-token'), `${t}\n`);
  if (fileToken) writeToken(fileToken);
  const fetch = async (url, init) => {
    assert.equal(url, 'http://127.0.0.1:18082/api/ade/health');
    if (!s.up) throw new TypeError('fetch failed');
    if (s.up.kind === 'other') return new Response('<html>', { status: 200 });
    if (init.headers.Origin !== s.up.origin) return new Response('{}', { status: 403 });
    if (init.headers.Authorization !== `Bearer ${s.up.token}`) return new Response('{}', { status: 401 });
    return new Response(JSON.stringify({ ok: true, mode: 'local_ade' }), { status: 200 });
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
  const wait = async () => {
    if (!pending) return;
    const p = pending;
    pending = null;
    if (s.dies) {
      p.child.stderr.emit('data', s.dies);
      p.child.exitCode = 1;
      p.child.emit('exit', 1);
      return;
    }
    writeToken(p.token);
    s.up = { origin: p.origin, token: p.token, child: p.child };
  };
  const end = (child) => {
    s.ended.push(child.pid);
    if (s.up?.child === child) s.up = null;
    child.exitCode = 0;
    child.emit('exit', 0);
  };
  const keeper = new AdeKeeper({ dir, addr: '127.0.0.1:18082', cli: () => 'C:\\zm\\zm-baton.exe', fetch, spawn, wait, end, startMs: 2000 });
  return { s, keeper, dir };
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
  test('tells apart a working ADE, a wrong token, a refused server, nothing and something else', async () => {
    const at = (status, body = '{}') => async () => new Response(body, { status });
    const base = 'http://127.0.0.1:18082';
    assert.equal(await probe(base, A, 't', at(200, '{"mode":"local_ade"}')), 'ok');
    assert.equal(await probe(base, A, 't', at(401)), 'token');
    assert.equal(await probe(base, A, 't', at(403)), 'origin');
    assert.equal(await probe(base, A, 't', async () => Promise.reject(new TypeError('fetch failed'))), 'down');
    assert.equal(await probe(base, A, 't', at(200, '<html>')), 'other');
    assert.equal(await probe(base, A, 't', at(500)), 'other');
  });
});

describe('AdeKeeper', () => {
  test('an ADE already running for this server is used as it is, and never stopped', async () => {
    const { s, keeper } = pc({ up: { origin: A, token: 'ext' }, fileToken: 'ext' });
    assert.deepEqual(await keeper.ensure(A), { baseUrl: 'http://127.0.0.1:18082', token: 'ext' });
    assert.equal(s.spawned.length, 0);
    keeper.stopNow();
    assert.deepEqual(s.ended, []);
  });

  test('none running: it starts one for this server only and gives its new token', async () => {
    const { s, keeper } = pc({ fileToken: 'old' });
    assert.deepEqual(await keeper.ensure(A), { baseUrl: 'http://127.0.0.1:18082', token: 't1' });
    assert.deepEqual(s.spawned[0].args, ['ade', 'serve', '--addr', '127.0.0.1:18082', '--allowed-origins', A]);
    assert.equal(s.spawned[0].file, 'C:\\zm\\zm-baton.exe');
    assert.equal(keeper.started, true);
  });

  test('two asking at once start one', async () => {
    const { s, keeper } = pc();
    const [x, y] = await Promise.all([keeper.ensure(A), keeper.ensure(A)]);
    assert.equal(s.spawned.length, 1);
    assert.deepEqual(x, y);
  });

  test('its own ADE, after a server change, is started again for the new server', async () => {
    const { s, keeper } = pc();
    await keeper.ensure(A);
    assert.deepEqual(await keeper.ensure(B), { baseUrl: 'http://127.0.0.1:18082', token: 't2' });
    assert.deepEqual(s.ended, [1000]);
    assert.equal(s.spawned[1].args.at(-1), B);
  });

  test('an ADE someone else started for another server is left running and said', async () => {
    const { s, keeper } = pc({ up: { origin: A, token: 'ext' }, fileToken: 'ext' });
    await assert.rejects(keeper.ensure(B), /이 서버\(http:\/\/127\.0\.0\.1:18091\)를 허락하지 않는다/);
    assert.equal(s.spawned.length, 0);
    assert.deepEqual(s.ended, []);
  });

  test('an ADE someone else started with another token is left running and said', async () => {
    const { s, keeper } = pc({ up: { origin: A, token: 'ext' }, fileToken: 'other' });
    await assert.rejects(keeper.ensure(A), /다른 토큰/);
    assert.equal(s.spawned.length, 0);
  });

  test('something else on the port is said, and nothing started', async () => {
    const { s, keeper } = pc({ up: { kind: 'other' } });
    await assert.rejects(keeper.ensure(A), /ADE가 아닌 프로그램/);
    assert.equal(s.spawned.length, 0);
  });

  test('a start that ends at once says what it printed', async () => {
    const { keeper } = pc({ dies: 'listen tcp 127.0.0.1:18082: bind: address already in use' });
    await assert.rejects(keeper.ensure(A), /ADE를 켜지 못했다: listen tcp 127\.0\.0\.1:18082: bind: address already in use/);
    assert.equal(keeper.started, false);
  });

  test('no zm-baton command: said, nothing started', async () => {
    const { keeper } = pc();
    const bareDir = mkdtempSync(join(tmpdir(), 'zmb-ade-'));
    dirs.push(bareDir);
    const bare = new AdeKeeper({ dir: bareDir, addr: '127.0.0.1:18082', cli: () => null, fetch: async () => Promise.reject(new TypeError('down')) });
    await assert.rejects(bare.ensure(A), /zm-baton 명령을 찾지 못해/);
    keeper.stopNow();
  });

  test('stopNow ends only the one it started', async () => {
    const { s, keeper } = pc();
    await keeper.ensure(A);
    keeper.stopNow();
    assert.deepEqual(s.ended, [1000]);
    assert.equal(keeper.started, false);
  });
});
