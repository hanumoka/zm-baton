// zm-baton desktop app (apps/desktop/README.md, zm-docs DEC-0278). It shows the Web screen the
// server serves. The window gets no Node access, may only show pages from that server, and is
// granted no browser permission.
//
// On a first start it opens 「서버 연결」, where a person types the server address. Once they sign in
// on the server's own sign-in screen, the app connects this PC as their device: the device token
// goes into the config.json the zm-baton command and hooks read. ZM_BATON_SERVER_URL skips the setup.
import { app, BrowserWindow, dialog, ipcMain, Menu, session, type Session } from 'electron';
import { createHash } from 'node:crypto';
import { writeFileSync } from 'node:fs';
import { hostname } from 'node:os';
import { join } from 'node:path';
import { configDir, connectDevice, normalizeServer, osName, probeServer, readDeviceConfig, readSignIn, readSettings, saveSettings } from './connect.js';

const DEFAULT_SERVER = 'http://127.0.0.1:18081';
let serverUrl = new URL(process.env.ZM_BATON_SERVER_URL ?? `${DEFAULT_SERVER}/`);
// Compat test only. With ZM_BATON_DESKTOP_CHECK=<file> the window stays hidden and the shell
// writes what it saw, then quits. Mode "run" (default) opens the newest work item and waits
// for its run to end: exit 0 if it did, 2 if time ran out. Mode "probe" only watches the page
// for the given time (used by test/probe.mjs) and exits 0.
const checkFile = process.env.ZM_BATON_DESKTOP_CHECK;
const checkMode = process.env.ZM_BATON_DESKTOP_CHECK_MODE === 'probe' ? 'probe' : 'run';
const checkSecondsRaw = Number(process.env.ZM_BATON_DESKTOP_CHECK_SECONDS ?? '120');
const checkSeconds = Number.isFinite(checkSecondsRaw) && checkSecondsRaw > 0 ? Math.min(checkSecondsRaw, 3600) : 120;

const webPreferences = {
  contextIsolation: true,
  sandbox: true,
  nodeIntegration: false,
  webSecurity: true,
} as const;

// Added to the server's responses; any policy the server sends itself still applies too.
const csp = [
  "default-src 'self'",
  "script-src 'self'",
  "style-src 'self'",
  "connect-src 'self'",
  "img-src 'self' data:",
  "frame-src 'none'",
  "child-src 'none'",
  "form-action 'self'",
  "object-src 'none'",
  "base-uri 'none'",
  "frame-ancestors 'none'",
].join('; ');

function fromServer(url: string, origin = serverUrl.origin): boolean {
  try {
    return new URL(url).origin === origin;
  } catch {
    return false;
  }
}

/** Off-server navigations stopped in this window, kept for the check file. */
const blocked: { how: string; url: string }[] = [];

type PageView = { lifecycle: string | null; status: string | null; events: number; nodeVisible: boolean; title: string };

const readPage = `(() => ({
  title: document.title,
  lifecycle: document.querySelector('[data-testid="run-lifecycle"]')?.textContent ?? null,
  status: document.querySelector('[data-testid="report-status"]')?.textContent ?? null,
  events: Number(document.querySelector('[data-testid="event-count"]')?.textContent ?? 0),
  nodeVisible: typeof require !== 'undefined' || typeof process !== 'undefined',
}))()`;

function writeCheck(file: string, result: object) {
  writeFileSync(
    file,
    JSON.stringify(
      { electron: process.versions.electron, chrome: process.versions.chrome, webPreferences, blocked, ...result },
      null,
      2,
    ),
  );
}

async function check(win: BrowserWindow, file: string): Promise<'ended' | 'timed_out' | 'observed'> {
  const started = Date.now();
  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
  const run = (code: string) => win.webContents.executeJavaScript(code);
  if (checkMode === 'probe') {
    await sleep(checkSeconds * 1000);
    writeCheck(file, { mode: checkMode, outcome: 'observed', url: win.webContents.getURL() });
    return 'observed';
  }
  // The newest work item is first; open it the way a person would, if the page has one.
  for (let i = 0; i < 20 && !(await run(`!!document.querySelector('ul.list button')`)); i++) await sleep(500);
  await run(`document.querySelector('ul.list button')?.click(); true`);
  const statusesSeen: string[] = [];
  let view: PageView | undefined;
  while (Date.now() - started < checkSeconds * 1000) {
    view = (await run(readPage)) as PageView;
    if (view.status && statusesSeen.at(-1) !== view.status) statusesSeen.push(view.status);
    if (view.lifecycle?.startsWith('ended')) break;
    await sleep(500);
  }
  const outcome = view?.lifecycle?.startsWith('ended') ? 'ended' : 'timed_out';
  writeCheck(file, {
    mode: checkMode,
    outcome,
    url: win.webContents.getURL(),
    statusesSeen,
    final: view,
    seconds: Math.round((Date.now() - started) / 1000),
  });
  return outcome;
}

/** Keeps a window on one server: `origin` is fixed when the window is made, whatever server is chosen later. */
function guardWindow(win: BrowserWindow, origin: string) {
  const contents = win.webContents;
  const home = `${origin}/`;
  contents.setWindowOpenHandler(({ url }) => {
    blocked.push({ how: 'new-window', url });
    return { action: 'deny' };
  });
  // Main-frame navigations, redirects (including the first load's) and frame navigations.
  contents.on('will-navigate', (event) => {
    if (!fromServer(event.url, origin)) {
      blocked.push({ how: 'navigate', url: event.url });
      event.preventDefault();
    }
  });
  contents.on('will-redirect', (event) => {
    if (!fromServer(event.url, origin)) {
      blocked.push({ how: 'redirect', url: event.url });
      event.preventDefault();
    }
  });
  contents.on('will-frame-navigate', (event) => {
    if (!event.isMainFrame && !fromServer(event.url, origin)) {
      blocked.push({ how: 'frame', url: event.url });
      event.preventDefault();
    }
  });
  // Last line: if the main frame still ends up off the server, go back to the server.
  contents.on('did-navigate', (_event, url) => {
    if (!fromServer(url, origin)) {
      blocked.push({ how: 'arrived', url });
      void contents.loadURL(home);
    }
  });
}

// ------------------------------------------------------------------ server setup and device

/**
 * Each server gets its own session (cookies, storage), so a sign-in cookie of one server never goes to
 * another on the same host: cookies are not kept apart by port (RFC 6265 §8.5). The window and the main
 * process's requests use the same one. Every session denies all permissions and adds the CSP.
 */
const prepared = new WeakSet<Session>();
function sessionFor(origin: string): Session {
  const ses = session.fromPartition(`persist:server-${createHash('sha256').update(origin).digest('hex').slice(0, 24)}`);
  if (prepared.has(ses)) return ses;
  prepared.add(ses);
  ses.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
  ses.setPermissionCheckHandler(() => false);
  ses.setDevicePermissionHandler(() => false);
  ses.webRequest.onHeadersReceived({ urls: [`${origin}/*`] }, (details, callback) => {
    const headers = { ...details.responseHeaders };
    const name = Object.keys(headers).find((k) => k.toLowerCase() === 'content-security-policy') ?? 'Content-Security-Policy';
    headers[name] = [...(headers[name] ?? []), csp];
    callback({ responseHeaders: headers });
  });
  return ses;
}

type Setup = { server: string; close: () => void };

/** The open 「서버 연결」, if any: the IPC handlers serve only it, so a late answer from a closed one changes nothing. */
let activeSetup: { win: BrowserWindow; suggested: string; problem: string | null; settle: (server: string) => void } | null = null;

/**
 * The two IPC handlers of 「서버 연결」, registered once. A request counts only if it comes from the open
 * setup window and that window is still the open one when the server has answered. The server is kept
 * in desktop.json before the window is told it worked; a failure to keep it is said in the window.
 */
function handleSetupRequests() {
  ipcMain.handle('zm-baton:suggested-server', (e) => {
    const s = activeSetup;
    return s && e.sender === s.win.webContents ? { server: s.suggested, problem: s.problem } : null;
  });
  ipcMain.handle('zm-baton:connect', async (e, typed: unknown) => {
    const s = activeSetup;
    if (!s || e.sender !== s.win.webContents) return { ok: false };
    try {
      const server = normalizeServer(String(typed));
      await probeServer(server);
      if (activeSetup !== s || s.win.isDestroyed()) return { ok: false };
      try {
        saveSettings(dir(), { ...readSettings(dir()), server });
      } catch (err) {
        const code = (err as NodeJS.ErrnoException).code;
        return { ok: false, message: `서버 주소를 저장하지 못했다(${code ?? 'error'}). 설정 폴더(${dir()})를 쓸 수 있는지 확인한다` };
      }
      s.settle(server);
      return { ok: true };
    } catch (err) {
      return { ok: false, message: err instanceof Error ? err.message : String(err) };
    }
  });
}

/**
 * 「서버 연결」: a small window of the app's own page, the only one with a preload. Only one is open at a
 * time. It resolves once the address answers as a zm-baton server and is kept, with a way to close it
 * after the server's window is up (so the app never has no window between the two), or with null if the
 * person closes it. `problem` is said on the screen from the start, as when the saved server does not answer.
 */
function askServer(problem: string | null, parent: BrowserWindow | null): Promise<Setup | null> {
  if (activeSetup) {
    activeSetup.win.focus();
    return Promise.resolve(null);
  }
  return new Promise<Setup | null>((resolve) => {
    const win = new BrowserWindow({
      width: 560,
      height: 560,
      title: 'zm-baton — 서버 연결',
      autoHideMenuBar: true,
      ...(parent && !parent.isDestroyed() ? { parent, modal: true } : {}),
      webPreferences: { ...webPreferences, preload: join(__dirname, 'setup-preload.js') },
    });
    win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
    win.webContents.on('will-navigate', (event) => event.preventDefault());
    let settled = false;
    const me = {
      win,
      suggested: suggestion(),
      problem,
      settle: (server: string) => {
        if (settled) return;
        settled = true;
        if (activeSetup === me) activeSetup = null;
        resolve({ server, close: () => !win.isDestroyed() && win.close() });
      },
    };
    activeSetup = me;
    win.on('closed', () => {
      if (activeSetup === me) activeSetup = null;
      if (settled) return;
      settled = true;
      resolve(null);
    });
    void win.loadFile(join(__dirname, '..', 'static', 'setup.html'));
  });
}

const dir = () => configDir(app.getPath('appData'));

/** What to suggest in 「서버 연결」: the saved server, else the one config.json names, else this PC's. */
function suggestion(): string {
  let fromConfig: string | undefined;
  try {
    fromConfig = readDeviceConfig(dir())?.server;
  } catch {
    // A config.json the app cannot read only means no suggestion from it.
  }
  return readSettings(dir()).server ?? fromConfig ?? DEFAULT_SERVER;
}

let mainWin: BrowserWindow | null = null;

/**
 * Opens the server's window at `start` (the server's root unless ZM_BATON_SERVER_URL named a page). It
 * replaces the one before (another server means another session), and a failed first load asks what
 * to do instead of quitting.
 */
function openServerWindow(origin: string, start = `${origin}/`) {
  serverUrl = new URL(start);
  const before = mainWin;
  // A copy: Electron writes into the object it is given.
  const win = new BrowserWindow({ width: 1200, height: 800, title: 'zm-baton', webPreferences: { ...webPreferences, session: sessionFor(origin) } });
  mainWin = win;
  guardWindow(win, origin);
  setMenu();
  const device = new DeviceWatch(win, origin);
  win.webContents.on('did-finish-load', () => void device.tick());
  win.webContents.on('did-navigate-in-page', () => void device.tick());
  const timer = setInterval(() => void device.tick(), 3000);
  win.on('closed', () => {
    clearInterval(timer);
    if (mainWin === win) mainWin = null;
  });
  if (before && !before.isDestroyed()) before.close();
  void load(win, origin, start);
}

async function load(win: BrowserWindow, origin: string, start: string) {
  for (;;) {
    try {
      await win.loadURL(start);
      return;
    } catch (err) {
      if (win.isDestroyed()) return;
      const { response } = await dialog.showMessageBox(win, {
        type: 'warning',
        title: 'zm-baton',
        message: `서버(${origin})의 화면을 열지 못했다`,
        detail: `${err instanceof Error ? err.message : String(err)}\n서버가 떠 있는지 확인한다.`,
        buttons: ['다시 시도', '서버 바꾸기…', '끝내기'],
        defaultId: 0,
        cancelId: 2,
        noLink: true,
      });
      if (win.isDestroyed()) return;
      if (response === 2) {
        app.quit();
        return;
      }
      // A server chosen: this window is replaced. Cancelled: ask again here.
      if (response === 1 && (await changeServer())) return;
    }
  }
}

/** 「서버 바꾸기…」: true when another server's window replaced this one. */
async function changeServer(): Promise<boolean> {
  const chosen = await askServer(null, mainWin);
  if (!chosen) return false;
  openServerWindow(chosen.server);
  chosen.close();
  return true;
}

/**
 * Every connect of the app runs one after another, whichever window asked: two windows of the same server
 * would otherwise both ask a new token for the same device, and the second token makes the first void.
 */
let connectQueue: Promise<unknown> = Promise.resolve();
function oneAtATime<T>(work: () => Promise<T>): Promise<T> {
  const run = connectQueue.then(work, work);
  connectQueue = run.catch(() => undefined);
  return run;
}

/**
 * Watches one server's window: once a person is signed in there, this PC becomes their device
 * (connect.ts). It checks again when the signed-in person changes, says a result once per person, and
 * says once that the sign-in state cannot be read. Its work counts only while its window is the app's
 * window: a closed window's late answer never writes config.json.
 */
class DeviceWatch {
  private busy = false;
  private handled: string | null = null; // the person last connected, or told of a failure
  private stateTrouble = false;

  constructor(
    private readonly win: BrowserWindow,
    private readonly origin: string,
  ) {}

  private current = () => !this.win.isDestroyed() && mainWin === this.win;

  /**
   * A note, not a question: shown as a box of its own, not attached to the window. A box attached to a
   * window locks that window until it is closed, and on Windows the pointer disappears over the locked
   * window, so a person who did not see the box found the app frozen (owner, 2026-12-03).
   */
  private tell(type: 'info' | 'warning', message: string, detail: string) {
    if (this.current()) void dialog.showMessageBox({ type, title: 'zm-baton', message, detail });
  }

  async tick() {
    if (this.busy || !this.current()) return;
    this.busy = true;
    try {
      const ses = this.win.webContents.session;
      const cookie = (await ses.cookies.get({ url: `${this.origin}/` })).map((c) => `${c.name}=${c.value}`).join('; ');
      let who;
      try {
        who = await readSignIn(this.origin, cookie);
      } catch (err) {
        if (!this.stateTrouble) {
          this.stateTrouble = true;
          this.tell('warning', '서버에서 로그인 상태를 읽지 못했다', `${err instanceof Error ? err.message : String(err)}\n이 PC를 기기로 연결하는 일은 서버가 답하면 이어서 한다.`);
        }
        return;
      }
      this.stateTrouble = false;
      if (!who) {
        this.handled = null; // signed out: whoever signs in next is checked again
        return;
      }
      if (this.handled === who.person || !this.current()) return;
      this.handled = who.person;
      const name = hostname();
      try {
        const { result } = await oneAtATime(() =>
          this.current() ? connectDevice({ server: this.origin, cookie, dir: dir(), name, os: osName(), who, current: this.current }) : Promise.resolve({ result: 'stale' as const, person: who.person }),
        );
        if (result === 'connected' || result === 'rekeyed') {
          this.tell('info', '이 PC를 내 기기로 연결했다', `기기 이름: ${name}\n이제 이 PC의 zm-baton 명령과 AI 세션 기록이 이 서버(${this.origin})로 간다. 「나」 → 「내 기기」에서 보인다.`);
        }
      } catch (err) {
        this.tell(
          'warning',
          '이 PC를 기기로 연결하지 못했다',
          `${err instanceof Error ? err.message : String(err)}\n앱을 다시 열면 다시 시도한다. 터미널에서는 zm-baton login --server ${this.origin} 으로도 연결할 수 있다.`,
        );
      }
    } finally {
      this.busy = false;
    }
  }
}

function setMenu() {
  Menu.setApplicationMenu(
    Menu.buildFromTemplate([
      {
        label: 'zm-baton',
        submenu: [
          { label: '서버 바꾸기…', click: () => void changeServer() },
          { role: 'reload', label: '새로 고침' },
          { type: 'separator' },
          { role: 'quit', label: '끝내기' },
        ],
      },
      { label: '편집', submenu: [{ role: 'undo' }, { role: 'redo' }, { type: 'separator' }, { role: 'cut' }, { role: 'copy' }, { role: 'paste' }, { role: 'selectAll' }] },
    ]),
  );
}

/**
 * The first window: ZM_BATON_SERVER_URL as it is; else the saved server if it answers; else
 * 「서버 연결」, saying why when the saved server did not answer. Closing 「서버 연결」 here quits.
 */
async function start() {
  if (process.env.ZM_BATON_SERVER_URL) {
    openServerWindow(serverUrl.origin, serverUrl.href);
    return;
  }
  const saved = readSettings(dir()).server;
  let problem: string | null = null;
  if (saved) {
    try {
      await probeServer(saved);
      openServerWindow(saved);
      return;
    } catch (err) {
      problem = `저장한 서버(${saved})에 연결하지 못했다. ${err instanceof Error ? err.message : String(err)}`;
    }
  }
  const chosen = await askServer(problem, null);
  if (!chosen) {
    app.quit();
    return;
  }
  openServerWindow(chosen.server);
  chosen.close();
}

/** Compat test only (ZM_BATON_DESKTOP_CHECK): one hidden window, no setup, no device, then quit. */
async function runCheck(file: string) {
  const origin = serverUrl.origin;
  const win = new BrowserWindow({ width: 1200, height: 800, title: 'zm-baton', show: false, webPreferences: { ...webPreferences, session: sessionFor(origin) } });
  guardWindow(win, origin);
  let outcome: string;
  try {
    await win.loadURL(serverUrl.href);
    outcome = await check(win, file);
  } catch (err) {
    writeCheck(file, { mode: checkMode, outcome: 'error', error: String(err), url: win.webContents.getURL() });
    app.exit(1);
    return;
  }
  if (outcome === 'timed_out') app.exit(2);
  else app.quit();
}

app.whenReady().then(() => {
  if (checkFile) return runCheck(checkFile);
  handleSetupRequests();
  return start();
});

// A window is open at every moment of a server change (the next opens before the last closes), so no
// windows left means the person closed the app.
app.on('window-all-closed', () => app.quit());
