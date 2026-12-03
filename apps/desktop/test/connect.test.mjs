// The desktop app's setup without Electron (src/connect.ts): server addresses, and connecting this
// PC once a person is signed in. Node built-ins only; the tokens are synthetic.
import assert from 'node:assert/strict';
import { mkdtempSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { configDir, connectDevice, normalizeServer, probeServer, readSettings, readSignIn, saveSettings } from '../dist/connect.js';

const S = 'http://127.0.0.1:18081';

/** A fake server: routes "METHOD path" to [status, body]; records what came. */
function fake(routes) {
  const seen = [];
  const f = async (url, init = {}) => {
    const u = new URL(url);
    const key = `${init.method ?? 'GET'} ${u.pathname}`;
    seen.push({ key, headers: init.headers ?? {}, body: init.body, redirect: init.redirect });
    const [status, body] = routes[key] ?? [404, { message: 'no' }];
    return new Response(typeof body === 'string' ? body : JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
  };
  return { f, seen };
}

const signedIn = (person = 'usr_owner') => ({ mode: 'required', person: { id: person }, csrf_token: 'csrf-synthetic' });
const issued = { device_id: 'dev_new', device_token: 'zmbd_synthetic' };
const folder = () => mkdtempSync(join(tmpdir(), 'zmb-'));
const save = (dir, v) => writeFileSync(join(dir, 'config.json'), typeof v === 'string' ? v : JSON.stringify(v));
const config = (dir) => JSON.parse(readFileSync(join(dir, 'config.json'), 'utf8'));
const connect = (dir, f) => connectDevice({ server: S, cookie: 'zmb_login=c', dir, name: 'pc', os: 'windows', fetch: f });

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

test('the sign-in state: nobody, someone, or an answer that is not the state at all (an error, not nobody)', async () => {
  assert.equal(await readSignIn(S, '', fake({ 'GET /api/auth/state': [200, { mode: 'required', person: null, csrf_token: null }] }).f), null);
  assert.equal(await readSignIn(S, '', fake({ 'GET /api/auth/state': [200, { mode: 'required', person: { id: 'usr_a' }, csrf_token: null }] }).f), null);
  assert.deepEqual(await readSignIn(S, 'c', fake({ 'GET /api/auth/state': [200, signedIn()] }).f), { mode: 'required', person: 'usr_owner', csrf: 'csrf-synthetic' });
  assert.deepEqual(await readSignIn(S, '', fake({ 'GET /api/auth/state': [200, { mode: 'local', person: { id: 'usr_local' }, csrf_token: null }] }).f), { mode: 'local', person: 'usr_local', csrf: null });
  await assert.rejects(readSignIn(S, 'c', fake({ 'GET /api/auth/state': [500, { message: 'down' }] }).f), /HTTP 500/);
  await assert.rejects(readSignIn(S, 'c', fake({ 'GET /api/auth/state': [200, '<html>'] }).f), /로그인 상태를 읽지 못했다/);
});

test('nobody signed in: nothing is registered', async () => {
  const dir = folder();
  const { f, seen } = fake({ 'GET /api/auth/state': [200, { mode: 'required', person: null, csrf_token: null }] });
  assert.deepEqual(await connect(dir, f), { result: 'not-signed-in', person: null });
  assert.equal(seen.length, 1);
});

test('signed in: registers this PC with the cookie and CSRF token, writes config.json, follows no redirect', async () => {
  const dir = folder();
  const { f, seen } = fake({ 'GET /api/auth/state': [200, signedIn()], 'POST /api/devices': [201, issued] });
  assert.deepEqual(await connect(dir, f), { result: 'connected', person: 'usr_owner' });
  const post = seen.find((s) => s.key === 'POST /api/devices');
  assert.equal(post.headers.Cookie, 'zmb_login=c');
  assert.equal(post.headers['X-CSRF-Token'], 'csrf-synthetic');
  assert.deepEqual(JSON.parse(post.body), { name: 'pc', os: 'windows' });
  assert.ok(seen.every((s) => s.redirect === 'error'));
  assert.deepEqual(config(dir), { server: S, ...issued });
  assert.deepEqual(readdirSync(dir), ['config.json'], 'no temporary file is left');
});

test('a saved token of this person and this device: nothing to do', async () => {
  const dir = folder();
  save(dir, { server: S, device_id: 'dev_old', device_token: 'zmbd_old' });
  const { f, seen } = fake({ 'GET /api/auth/state': [200, signedIn()], 'GET /api/devices/self': [200, { device_id: 'dev_old', user_id: 'usr_owner' }] });
  assert.equal((await connect(dir, f)).result, 'already');
  assert.equal(seen.find((s) => s.key === 'GET /api/devices/self').headers.Authorization, 'Bearer zmbd_old');
  assert.ok(!seen.some((s) => s.key.startsWith('POST')));
});

test('another person signs in on the same server: this PC becomes theirs, and the first person\'s device gets no new token', async () => {
  const dir = folder();
  save(dir, { server: S, device_id: 'dev_first', device_token: 'zmbd_first' });
  const { f, seen } = fake({
    'GET /api/auth/state': [200, signedIn('usr_second')],
    'GET /api/devices/self': [200, { device_id: 'dev_first', user_id: 'usr_first' }],
    'POST /api/devices': [201, issued],
  });
  assert.deepEqual(await connect(dir, f), { result: 'connected', person: 'usr_second' });
  assert.ok(!seen.some((s) => s.key === 'POST /api/devices/dev_first/token'));
  assert.equal(config(dir).device_id, 'dev_new');
});

test('a saved device the server no longer takes (401) gets a token for itself, or a new device when unknown', async () => {
  const dir = folder();
  save(dir, { server: S + '/', device_id: 'dev_old', device_token: 'zmbd_stale' });
  const rekey = fake({
    'GET /api/auth/state': [200, signedIn()],
    'GET /api/devices/self': [401, { message: '모르는 기기 토큰이다' }],
    'POST /api/devices/dev_old/token': [200, { device_id: 'dev_old', device_token: 'zmbd_fresh' }],
  });
  assert.equal((await connect(dir, rekey.f)).result, 'rekeyed');
  assert.equal(config(dir).device_token, 'zmbd_fresh');

  save(dir, { server: S, device_id: 'dev_gone', device_token: 'zmbd_stale' });
  const fresh = fake({ 'GET /api/auth/state': [200, signedIn()], 'GET /api/devices/self': [401, {}], 'POST /api/devices': [201, issued] });
  assert.equal((await connect(dir, fresh.f)).result, 'connected');
  assert.equal(config(dir).device_id, 'dev_new');
});

test('a server in trouble (5xx on self) never replaces a token that may still work', async () => {
  const dir = folder();
  const before = JSON.stringify({ server: S, device_id: 'dev_old', device_token: 'zmbd_old' });
  save(dir, before);
  const { f, seen } = fake({ 'GET /api/auth/state': [200, signedIn()], 'GET /api/devices/self': [503, { message: 'busy' }] });
  await assert.rejects(connect(dir, f), /HTTP 503/);
  assert.ok(!seen.some((s) => s.key.startsWith('POST')));
  assert.equal(readFileSync(join(dir, 'config.json'), 'utf8'), before);
});

test('a saved device of another server is replaced by this one', async () => {
  const dir = folder();
  save(dir, { server: 'http://127.0.0.1:9999', device_id: 'dev_other', device_token: 'zmbd_other' });
  const { f, seen } = fake({ 'GET /api/auth/state': [200, signedIn()], 'POST /api/devices': [201, issued] });
  assert.equal((await connect(dir, f)).result, 'connected');
  assert.ok(!seen.some((s) => s.key.includes('/api/devices/self')), 'the other server token is never sent here');
  assert.equal(config(dir).server, S);
});

test('a config.json that cannot be read, or is not the command\'s, is left byte for byte and nothing is registered', async () => {
  for (const broken of ['{"server":', 'null', '[]', '"text"', '{"server":"http://x"}', '{"server":"http://x","device_id":"d","device_token":5}']) {
    const dir = folder();
    save(dir, broken);
    const { f, seen } = fake({ 'GET /api/auth/state': [200, signedIn()], 'POST /api/devices': [201, issued] });
    await assert.rejects(connect(dir, f), /설정 파일/, broken);
    assert.ok(!seen.some((s) => s.key.startsWith('POST')), broken);
    assert.equal(readFileSync(join(dir, 'config.json'), 'utf8'), broken);
  }
});

test('a refused registration, or one without an id and token, is an error and writes nothing', async () => {
  for (const answer of [[403, { message: 'no' }], [201, {}], [201, { device_id: 'dev_x', device_token: '' }]]) {
    const dir = folder();
    const { f } = fake({ 'GET /api/auth/state': [200, signedIn()], 'POST /api/devices': answer });
    await assert.rejects(connect(dir, f), /./);
    assert.deepEqual(readdirSync(dir), []);
  }
});

test('the error about a broken config.json names the file, never what is in it', async () => {
  const dir = folder();
  save(dir, '{"server":"http://x","device_id":"d","device_token":"zmbd_secret_synthetic",');
  const { f } = fake({ 'GET /api/auth/state': [200, signedIn()] });
  const err = await connect(dir, f).catch((e) => e);
  assert.match(err.message, /config\.json/);
  assert.doesNotMatch(err.message, /zmbd_secret_synthetic/);
});

test('a self answer that names no owner, or a device other than the saved one (whoever owns it), changes nothing', async () => {
  for (const body of [{}, { device_id: 'dev_old' }, { device_id: 'dev_elsewhere', user_id: 'usr_owner' }, { device_id: 'dev_elsewhere', user_id: 'usr_other' }]) {
    const dir = folder();
    const before = JSON.stringify({ server: S, device_id: 'dev_old', device_token: 'zmbd_old' });
    save(dir, before);
    const { f, seen } = fake({ 'GET /api/auth/state': [200, signedIn()], 'GET /api/devices/self': [200, body], 'POST /api/devices': [201, issued] });
    await assert.rejects(connect(dir, f), /그대로 두었다/, JSON.stringify(body));
    assert.ok(!seen.some((s) => s.key.startsWith('POST')), JSON.stringify(body));
    assert.equal(readFileSync(join(dir, 'config.json'), 'utf8'), before);
  }
});

test('a connect whose window is gone by the time the server answers writes nothing', async () => {
  const dir = folder();
  save(dir, { server: S, device_id: 'dev_b', device_token: 'zmbd_b' });
  const { f } = fake({ 'GET /api/auth/state': [200, signedIn()], 'POST /api/devices': [201, issued] });
  const out = await connectDevice({ server: 'http://127.0.0.1:18082', cookie: 'c', dir, name: 'pc', os: 'windows', fetch: f, current: () => false });
  assert.equal(out.result, 'stale');
  assert.equal(config(dir).device_id, 'dev_b');
});

test('a sign-in already read is used as it is: the state is not asked twice', async () => {
  const dir = folder();
  const { f, seen } = fake({ 'POST /api/devices': [201, issued] });
  const out = await connectDevice({ server: S, cookie: 'c', dir, name: 'pc', os: 'windows', fetch: f, who: { mode: 'required', person: 'usr_owner', csrf: 'csrf-synthetic' } });
  assert.equal(out.result, 'connected');
  assert.ok(!seen.some((s) => s.key === 'GET /api/auth/state'));
});

test('a connect whose window goes away while it waits for the server sends nothing more', async () => {
  const dir = folder();
  save(dir, { server: S, device_id: 'dev_old', device_token: 'zmbd_stale' });
  let live = true;
  const { f: inner, seen } = fake({ 'GET /api/devices/self': [401, {}], 'POST /api/devices/dev_old/token': [200, { device_id: 'dev_old', device_token: 'zmbd_x' }] });
  const f = async (url, init) => {
    const res = await inner(url, init);
    if (new URL(url).pathname === '/api/devices/self') live = false; // the window is replaced while self is answered
    return res;
  };
  const out = await connectDevice({ server: S, cookie: 'c', dir, name: 'pc', os: 'windows', fetch: f, who: { mode: 'required', person: 'usr_owner', csrf: 'x' }, current: () => live });
  assert.equal(out.result, 'stale');
  assert.ok(!seen.some((s) => s.key.startsWith('POST')), 'no new token for a window that is gone');
  assert.equal(config(dir).device_token, 'zmbd_stale');
});

test('choosing a server keeps the other keys of desktop.json', () => {
  const dir = folder();
  writeFileSync(join(dir, 'desktop.json'), JSON.stringify({ server: 'http://old', extra: { enabled: true } }));
  saveSettings(dir, { ...readSettings(dir), server: S });
  assert.deepEqual(JSON.parse(readFileSync(join(dir, 'desktop.json'), 'utf8')), { server: S, extra: { enabled: true } });
  writeFileSync(join(dir, 'desktop.json'), JSON.stringify({ server: 5, keep: 1 }));
  assert.deepEqual(readSettings(dir), { keep: 1 });
});
