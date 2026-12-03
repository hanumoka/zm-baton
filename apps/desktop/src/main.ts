// zm-baton desktop app (apps/desktop/README.md, zm-docs DEC-0278). It shows the Web screen the
// server serves. The window gets no Node access, may only show pages from that server, and is
// granted no browser permission.
//
// On a first start it opens 「서버 연결」, where a person types the server address. Once they sign in
// on the server's own sign-in screen, the app connects this PC as their device: the device token
// goes into the config.json the zm-baton command and hooks read. ZM_BATON_SERVER_URL skips the setup.
import { app, BrowserWindow, dialog, ipcMain, Menu, session } from 'electron';
import { writeFileSync } from 'node:fs';
import { hostname } from 'node:os';
import { join } from 'node:path';
import { configDir, connectDevice, normalizeServer, osName, probeServer, readDeviceConfig, readSettings, saveSettings } from './connect.js';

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

function fromServer(url: string): boolean {
  try {
    return new URL(url).origin === serverUrl.origin;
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

function guardWindow(win: BrowserWindow) {
  const contents = win.webContents;
  contents.setWindowOpenHandler(({ url }) => {
    blocked.push({ how: 'new-window', url });
    return { action: 'deny' };
  });
  // Main-frame navigations, redirects (including the first load's) and frame navigations.
  contents.on('will-navigate', (event) => {
    if (!fromServer(event.url)) {
      blocked.push({ how: 'navigate', url: event.url });
      event.preventDefault();
    }
  });
  contents.on('will-redirect', (event) => {
    if (!fromServer(event.url)) {
      blocked.push({ how: 'redirect', url: event.url });
      event.preventDefault();
    }
  });
  contents.on('will-frame-navigate', (event) => {
    if (!event.isMainFrame && !fromServer(event.url)) {
      blocked.push({ how: 'frame', url: event.url });
      event.preventDefault();
    }
  });
  // Last line: if the main frame still ends up off the server, go back to the server.
  contents.on('did-navigate', (_event, url) => {
    if (!fromServer(url)) {
      blocked.push({ how: 'arrived', url });
      void contents.loadURL(serverUrl.href);
    }
  });
}

// ------------------------------------------------------------------ server setup and device

/**
 * 「서버 연결」: a small window of the app's own page, the only one with a preload. It resolves with
 * the server's origin once that answers as a zm-baton server, or null if the person closes it.
 */
let settingUp = false;

function askServer(suggested: string): Promise<string | null> {
  settingUp = true;
  return new Promise((resolve) => {
    const win = new BrowserWindow({
      width: 560,
      height: 540,
      title: 'zm-baton — 서버 연결',
      autoHideMenuBar: true,
      webPreferences: { ...webPreferences, preload: join(__dirname, 'setup-preload.js') },
    });
    win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
    win.webContents.on('will-navigate', (event) => event.preventDefault());
    let done = false;
    const finish = (server: string | null) => {
      if (done) return;
      done = true;
      ipcMain.removeHandler('zm-baton:suggested-server');
      ipcMain.removeHandler('zm-baton:connect');
      resolve(server);
      if (!win.isDestroyed()) win.close();
    };
    ipcMain.handle('zm-baton:suggested-server', (e) => (e.sender === win.webContents ? suggested : ''));
    ipcMain.handle('zm-baton:connect', async (e, typed: unknown) => {
      if (e.sender !== win.webContents) return { ok: false };
      try {
        const server = normalizeServer(String(typed));
        await probeServer(server);
        finish(server);
        return { ok: true };
      } catch (err) {
        return { ok: false, message: err instanceof Error ? err.message : String(err) };
      }
    });
    win.on('closed', () => finish(null));
    void win.loadFile(join(__dirname, '..', 'static', 'setup.html'));
  });
}

const dir = () => configDir(app.getPath('appData'));

/** The server to show: the environment, else the one chosen before, else 「서버 연결」. */
async function chooseServer(): Promise<boolean> {
  if (process.env.ZM_BATON_SERVER_URL) return true;
  const saved = readSettings(dir()).server;
  if (saved) {
    serverUrl = new URL(`${saved}/`);
    return true;
  }
  return pickServer();
}

async function pickServer(): Promise<boolean> {
  const suggested = readSettings(dir()).server ?? readDeviceConfig(dir())?.server ?? DEFAULT_SERVER;
  const server = await askServer(suggested);
  if (!server) return false;
  saveSettings(dir(), { ...readSettings(dir()), server });
  serverUrl = new URL(`${server}/`);
  return true;
}

let connecting = false;
let connectedTo: string | null = null;

/**
 * Called after each page load and every few seconds: once a person is signed in to the window, this
 * PC becomes their device (connect.ts). It tells the person once, and keeps quiet when nothing is due.
 */
async function connectWhenSignedIn(win: BrowserWindow) {
  const server = serverUrl.origin;
  if (connecting || connectedTo === server || checkFile) return;
  connecting = true;
  try {
    const cookies = await session.defaultSession.cookies.get({ url: serverUrl.href });
    const cookie = cookies.map((c) => `${c.name}=${c.value}`).join('; ');
    const name = hostname();
    const result = await connectDevice({ server, cookie, dir: dir(), name, os: osName() });
    if (result === 'not-signed-in') return;
    connectedTo = server;
    if (result !== 'already' && !win.isDestroyed()) {
      void dialog.showMessageBox(win, {
        type: 'info',
        title: 'zm-baton',
        message: '이 PC를 내 기기로 연결했다',
        detail: `기기 이름: ${name}\n이제 이 PC의 zm-baton 명령과 AI 세션 기록이 이 서버(${server})로 간다. 「나」 → 「내 기기」에서 보인다.`,
      });
    }
  } catch (err) {
    connectedTo = server; // once per server and start: a failure is said, not retried every few seconds
    if (!win.isDestroyed()) {
      void dialog.showMessageBox(win, {
        type: 'warning',
        title: 'zm-baton',
        message: '이 PC를 기기로 연결하지 못했다',
        detail: `${err instanceof Error ? err.message : String(err)}\n앱을 다시 열면 다시 시도한다. 터미널에서 zm-baton login --web으로도 연결할 수 있다.`,
      });
    }
  } finally {
    connecting = false;
  }
}

function setMenu(win: BrowserWindow) {
  Menu.setApplicationMenu(
    Menu.buildFromTemplate([
      {
        label: 'zm-baton',
        submenu: [
          {
            label: '서버 바꾸기…',
            click: async () => {
              if (await pickServer()) {
                connectedTo = null;
                await win.loadURL(serverUrl.href);
              }
            },
          },
          { role: 'reload', label: '새로 고침' },
          { type: 'separator' },
          { role: 'quit', label: '끝내기' },
        ],
      },
      { label: '편집', submenu: [{ role: 'undo' }, { role: 'redo' }, { type: 'separator' }, { role: 'cut' }, { role: 'copy' }, { role: 'paste' }, { role: 'selectAll' }] },
    ]),
  );
}

app.whenReady().then(async () => {
  const ses = session.defaultSession;
  ses.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
  ses.setPermissionCheckHandler(() => false);
  ses.setDevicePermissionHandler(() => false);
  ses.webRequest.onHeadersReceived({ urls: ['http://*/*', 'https://*/*'] }, (details, callback) => {
    if (!fromServer(details.url)) {
      callback({});
      return;
    }
    const headers = { ...details.responseHeaders };
    const name = Object.keys(headers).find((k) => k.toLowerCase() === 'content-security-policy') ?? 'Content-Security-Policy';
    headers[name] = [...(headers[name] ?? []), csp];
    callback({ responseHeaders: headers });
  });

  if (!checkFile && !(await chooseServer())) {
    app.quit();
    return;
  }

  // A copy: Electron writes into the object it is given.
  const win = new BrowserWindow({ width: 1200, height: 800, title: 'zm-baton', show: !checkFile, webPreferences: { ...webPreferences } });
  guardWindow(win);
  settingUp = false;
  if (!checkFile) {
    setMenu(win);
    win.webContents.on('did-finish-load', () => void connectWhenSignedIn(win));
    win.webContents.on('did-navigate-in-page', () => void connectWhenSignedIn(win));
    const timer = setInterval(() => void connectWhenSignedIn(win), 3000);
    win.on('closed', () => clearInterval(timer));
  }

  let outcome: string | undefined;
  try {
    await win.loadURL(serverUrl.href);
    if (checkFile) outcome = await check(win, checkFile);
  } catch (err) {
    if (checkFile) writeCheck(checkFile, { mode: checkMode, outcome: 'error', error: String(err), url: win.webContents.getURL() });
    app.exit(1);
    return;
  }
  if (outcome === 'timed_out') app.exit(2);
  else if (checkFile) app.quit();
});

app.on('window-all-closed', () => {
  // The setup window closing before the main one opens is not the end.
  if (BrowserWindow.getAllWindows().length === 0 && !settingUp) app.quit();
});
