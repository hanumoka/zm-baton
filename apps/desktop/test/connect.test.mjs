// The desktop app's setup without Electron (src/connect.ts): server addresses, and connecting this
// PC once a person is signed in. Node built-ins only; the tokens are synthetic.
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { configDir, connectDevice, normalizeServer, probeServer } from '../dist/connect.js';

const S = 'http://127.0.0.1:18081';

/** A fake server: routes "METHOD path" to [status, body]; records what came. */
function fake(routes) {
  const seen = [];
  const f = async (url, init = {}) => {
    const u = new URL(url);
    const key = `${init.method ?? 'GET'} ${u.pathname}`;
    seen.push({ key, headers: init.headers ?? {}, body: init.body, redirect: init.redirect });
    const [status, body] = routes[key] ?? [404, { message: 'no' }];
    return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
  };
  return { f, seen };
}

const signedIn = { mode: 'required', person: { id: 'usr_owner' }, csrf_token: 'csrf-synthetic' };
const issued = { device_id: 'dev_new', device_token: 'zmbd_synthetic' };

test('a typed address becomes an origin, and anything else is refused in plain words', () => {
  assert.equal(normalizeServer(' 127.0.0.1:18081 '), S);
  assert.equal(normalizeServer('http://127.0.0.1:18081/'), S);
  assert.equal(normalizeServer('https://baton.example.org'), 'https://baton.example.org');
  for (const bad of ['', 'ftp://x', 'http://u:p@x', 'http://x/?a=1', 'http://x/#y', 'http://x/sub']) {
    assert.throws(() => normalizeServer(bad), /./, bad);
  }
});

test('the config folder is the one the zm-baton command uses', () => {
  assert.equal(configDir('C:/Users/a/AppData/Roaming', {}), join('C:/Users/a/AppData/Roaming', 'zm-baton'));
  assert.equal(configDir('ignored', { ZM_BATON_HOME: '/tmp/zb' }), '/tmp/zb');
});

test('a server that does not answer as zm-baton is said so', async () => {
  await assert.rejects(probeServer(S, fake({}).f), /zm-baton 서버가 아니다/);
  await assert.rejects(probeServer(S, async () => { throw new TypeError('fetch failed'); }), /답이 없다/);
  assert.deepEqual(await probeServer(S, fake({ 'GET /api/auth/state': [200, { mode: 'required' }] }).f), { mode: 'required' });
});

test('nobody signed in: nothing is registered', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'zmb-'));
  const { f, seen } = fake({ 'GET /api/auth/state': [200, { mode: 'required', person: null, csrf_token: null }] });
  assert.equal(await connectDevice({ server: S, cookie: '', dir, name: 'pc', os: 'windows', fetch: f }), 'not-signed-in');
  assert.equal(seen.length, 1);
});

test('signed in: registers this PC with the cookie and CSRF token, writes config.json, follows no redirect', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'zmb-'));
  const { f, seen } = fake({ 'GET /api/auth/state': [200, signedIn], 'POST /api/devices': [201, issued] });
  assert.equal(await connectDevice({ server: S, cookie: 'zmb_login=c', dir, name: 'pc', os: 'windows', fetch: f }), 'connected');
  const post = seen.find((s) => s.key === 'POST /api/devices');
  assert.equal(post.headers.Cookie, 'zmb_login=c');
  assert.equal(post.headers['X-CSRF-Token'], 'csrf-synthetic');
  assert.deepEqual(JSON.parse(post.body), { name: 'pc', os: 'windows' });
  assert.ok(seen.every((s) => s.redirect === 'error'));
  assert.deepEqual(JSON.parse(readFileSync(join(dir, 'config.json'), 'utf8')), { server: S, ...issued });
});

test('a saved token the server still takes: nothing to do', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'zmb-'));
  writeFileSync(join(dir, 'config.json'), JSON.stringify({ server: S, device_id: 'dev_old', device_token: 'zmbd_old' }));
  const { f, seen } = fake({ 'GET /api/auth/state': [200, signedIn], 'GET /api/devices/self': [200, { device_id: 'dev_old' }] });
  assert.equal(await connectDevice({ server: S, cookie: 'c', dir, name: 'pc', os: 'windows', fetch: f }), 'already');
  assert.equal(seen.find((s) => s.key === 'GET /api/devices/self').headers.Authorization, 'Bearer zmbd_old');
  assert.ok(!seen.some((s) => s.key.startsWith('POST')));
});

test('a saved device the server no longer takes gets a token for itself, or a new device when unknown', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'zmb-'));
  writeFileSync(join(dir, 'config.json'), JSON.stringify({ server: S + '/', device_id: 'dev_old', device_token: 'zmbd_stale' }));
  const rekey = fake({
    'GET /api/auth/state': [200, signedIn],
    'GET /api/devices/self': [401, { message: '모르는 기기 토큰이다' }],
    'POST /api/devices/dev_old/token': [200, { device_id: 'dev_old', device_token: 'zmbd_fresh' }],
  });
  assert.equal(await connectDevice({ server: S, cookie: 'c', dir, name: 'pc', os: 'windows', fetch: rekey.f }), 'rekeyed');
  assert.equal(JSON.parse(readFileSync(join(dir, 'config.json'), 'utf8')).device_token, 'zmbd_fresh');

  writeFileSync(join(dir, 'config.json'), JSON.stringify({ server: S, device_id: 'dev_gone', device_token: 'zmbd_stale' }));
  const fresh = fake({ 'GET /api/auth/state': [200, signedIn], 'GET /api/devices/self': [401, {}], 'POST /api/devices': [201, issued] });
  assert.equal(await connectDevice({ server: S, cookie: 'c', dir, name: 'pc', os: 'windows', fetch: fresh.f }), 'connected');
  assert.equal(JSON.parse(readFileSync(join(dir, 'config.json'), 'utf8')).device_id, 'dev_new');
});

test('a saved device of another server is replaced by this one', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'zmb-'));
  writeFileSync(join(dir, 'config.json'), JSON.stringify({ server: 'http://127.0.0.1:9999', device_id: 'dev_other', device_token: 'zmbd_other' }));
  const { f, seen } = fake({ 'GET /api/auth/state': [200, signedIn], 'POST /api/devices': [201, issued] });
  assert.equal(await connectDevice({ server: S, cookie: 'c', dir, name: 'pc', os: 'windows', fetch: f }), 'connected');
  assert.ok(!seen.some((s) => s.key.includes('/api/devices/self')), 'the other server token is never sent here');
  assert.equal(JSON.parse(readFileSync(join(dir, 'config.json'), 'utf8')).server, S);
});

test('a refused registration is an error and writes nothing', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'zmb-'));
  const { f } = fake({ 'GET /api/auth/state': [200, signedIn], 'POST /api/devices': [403, { message: 'no' }] });
  await assert.rejects(connectDevice({ server: S, cookie: 'c', dir, name: 'pc', os: 'windows', fetch: f }), /HTTP 403/);
  assert.throws(() => readFileSync(join(dir, 'config.json')));
});
