// zm-baton desktop app (apps/desktop/README.md, zm-docs DEC-0278). It shows the Web screen the
// server serves. The window gets no Node access, may only show pages from that server, and is
// granted no browser permission.
//
// On a first start it opens 「서버 연결」, where a person types the server address. Once they sign in
// on the server's own sign-in screen, the app connects this PC as their device: the device token
// goes into the config.json the zm-baton command and hooks read. ZM_BATON_SERVER_URL skips the setup.
//
// 「프로젝트 폴더 더하기…」 makes a folder a Git repository with a first commit and registers it with
// the zm-baton command; the development workspace screen gets this PC's ADE from the app, which starts
// it if need be (zm-docs DEC-0281).
import { app, BrowserWindow, dialog, ipcMain, Menu, session, type Session } from 'electron';
import { createHash } from 'node:crypto';
import { writeFileSync } from 'node:fs';
import { hostname } from 'node:os';
import { basename, join } from 'node:path';
import { AdeKeeper, adeAddr, DEFAULT_ADE_ADDR } from './ade.js';
import { configDir, connectDevice, normalizeServer, osName, probeServer, readDeviceConfig, readSignIn, readSettings, saveSettings } from './connect.js';
import { addProject, findCli, inspectFolder, plan, refuseFolder, refuseRepoName, repoName, type FirstCommit } from './project.js';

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

/** Where the development workspace's ADE listens; ZM_BATON_ADE_ADDR is for tests and must be 127.0.0.1:<port>. */
const ADE_ADDR = (() => {
  try {
    return adeAddr();
  } catch {
    return DEFAULT_ADE_ADDR;
  }
})();

// Added to the server's responses; any policy the server sends itself still applies too. The page may
// reach its server and this PC's ADE, nothing else.
const csp = [
  "default-src 'self'",
  "script-src 'self'",
  "style-src 'self'",
  `connect-src 'self' http://${ADE_ADDR} ws://${ADE_ADDR}`,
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
/** Each server window's server, fixed when the window is made. */
const windowOrigins = new WeakMap<BrowserWindow, string>();

/**
 * Opens the server's window at `start` (the server's root unless ZM_BATON_SERVER_URL named a page). It
 * replaces the one before (another server means another session), and a failed first load asks what
 * to do instead of quitting.
 */
function openServerWindow(origin: string, start = `${origin}/`) {
  serverUrl = new URL(start);
  const before = mainWin;
  // A copy: Electron writes into the object it is given.
  const win = new BrowserWindow({
    width: 1200,
    height: 800,
    title: 'zm-baton',
    webPreferences: { ...webPreferences, session: sessionFor(origin), preload: join(__dirname, 'server-preload.js') },
  });
  mainWin = win;
  windowOrigins.set(win, origin);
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

/**
 * 「서버 바꾸기…」: true when another server's window replaced this one. An ADE this app started for the
 * last server is started again for the new one at once (DEC-0281 4항), not when the new page first asks:
 * it must stop allowing the last server, and its terminals end with it. A start still under way for the
 * last server finishes first and is then replaced.
 */
async function changeServer(): Promise<boolean> {
  const chosen = await askServer(null, mainWin);
  if (!chosen) return false;
  openServerWindow(chosen.server);
  chosen.close();
  // Also when the last server's page is still having one started: retarget waits for that, then replaces it.
  keeper?.retarget(chosen.server).catch((err) => note('warning', '개발 워크스페이스의 ADE를 새 서버에 맞게 다시 켜지 못했다', problem(err)));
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

// ------------------------------------------------------------------ project folders and ADE

const problem = (err: unknown) => {
  const e = err as NodeJS.ErrnoException;
  if (e?.code === 'ENOENT') return `실행할 프로그램을 찾지 못했다(${e.path ?? 'git'}). Git과 zm-baton 명령이 이 PC에 설치되어 있는지 확인한다`;
  return err instanceof Error ? err.message : String(err);
};

/** A note, not a question: a box of its own, so it never locks the app window (see DeviceWatch.tell). */
function note(type: 'info' | 'warning', message: string, detail: string) {
  void dialog.showMessageBox({ type, title: 'zm-baton', message, detail });
}

let keeper: AdeKeeper | null = null;
function ade(): AdeKeeper {
  keeper ??= new AdeKeeper({ dir: dir(), addr: ADE_ADDR, cli: () => findCli() });
  return keeper;
}

/**
 * The development workspace screen asks for this PC's ADE. Only the main frame of the app's window on
 * its own server is answered, and only while that window is the app's window; the answer is the ADE's
 * address and token, or what went wrong.
 */
function handleServerRequests() {
  /** The asking frame is still the main frame of the app's window, on that window's server. */
  const asking = (e: Electron.IpcMainInvokeEvent, win: BrowserWindow, origin: string) => {
    try {
      const frame = e.senderFrame;
      return mainWin === win && !win.isDestroyed() && e.sender === win.webContents && !!frame && frame === win.webContents.mainFrame && frame.origin === origin;
    } catch {
      return false; // a frame that went away
    }
  };
  ipcMain.handle('zm-baton:ade', async (e) => {
    const win = mainWin;
    const origin = win ? windowOrigins.get(win) : undefined;
    if (!win || !origin || !asking(e, win, origin)) return null;
    try {
      const link = await ade().ensure(origin);
      // Asked again after the wait: the page may have gone to another server or the window been replaced.
      return asking(e, win, origin) ? link : null;
    } catch (err) {
      return asking(e, win, origin) ? { problem: problem(err) } : null;
    }
  });
}

let addingFolder = false;

/**
 * 「프로젝트 폴더 더하기…」: a person picks (or makes) a folder; the app says what it will do and, once
 * they agree, makes it a repository with a first commit if need be and registers it (project.ts). Then it
 * starts the ADE so the development workspace can open the new repository.
 */
async function addProjectFolder() {
  const win = mainWin;
  if (!win || win.isDestroyed()) return;
  if (addingFolder) {
    note('info', '앞의 프로젝트 폴더를 더하는 중이다', '그 일이 끝난 뒤 다시 고른다.');
    return;
  }
  addingFolder = true;
  try {
    const cli = findCli();
    if (!cli) {
      note('warning', 'zm-baton 명령을 찾지 못했다', '저장소 등록은 이 PC의 zm-baton 명령이 한다. 설치 안내의 「zm-baton 명령 설치」대로 설치한 뒤 다시 더한다.');
      return;
    }
    const pick = await dialog.showOpenDialog(win, {
      title: '프로젝트 폴더 고르기',
      buttonLabel: '이 폴더 쓰기',
      properties: ['openDirectory', 'createDirectory'],
    });
    if (pick.canceled || !pick.filePaths[0] || win.isDestroyed()) return;
    const picked = pick.filePaths[0];
    const refused = refuseFolder(picked);
    if (refused) {
      note('warning', '이 폴더는 프로젝트로 더할 수 없다', refused);
      return;
    }
    const folder = await inspectFolder(picked);
    // The repository the folder is in is what gets committed and registered: the same rules hold for it.
    const refusedRoot = folder.root ? refuseFolder(folder.root) : null;
    if (refusedRoot) {
      note('warning', '이 폴더는 프로젝트로 더할 수 없다', `고른 폴더가 들어 있는 저장소가 거절하는 폴더다. ${refusedRoot}`);
      return;
    }
    const name = repoName(folder);
    // The server keeps the repository under this name: a name it refuses must stop us before a commit.
    const refusedName = refuseRepoName(name);
    if (refusedName) {
      note('warning', '이 폴더는 프로젝트로 더할 수 없다', refusedName);
      return;
    }
    const steps = (f: FirstCommit) => plan(folder, f).map((s, i) => `  ${i + 1}. ${s}`).join('\n');
    let first: FirstCommit = 'empty';
    if (!folder.hasCommit && folder.entries > 0 && folder.notAllFiles.length > 0) {
      // 「파일을 모두 넣어」 would commit something it does not say: only the empty first commit is offered.
      const { response } = await dialog.showMessageBox(win, {
        type: 'question',
        title: 'zm-baton',
        message: `${name} 폴더를 프로젝트로 더한다. 첫 커밋은 빈 커밋만 남길 수 있다`,
        detail: `이 폴더에는 아직 커밋이 없고 항목이 ${folder.entries}개 있다. 다음 때문에 파일을 모두 넣는 첫 커밋은 하지 않는다.\n${folder.notAllFiles.map((p) => `  - ${p}`).join('\n')}\n\n앱이 다음을 한다.\n${steps('empty')}\n  파일은 그대로 남는다. 넣을 파일은 직접 커밋한다.`,
        buttons: ['빈 첫 커밋으로 더하기', '그만두기'],
        defaultId: 0,
        cancelId: 1,
        noLink: true,
      });
      if (response !== 0 || win.isDestroyed()) return;
    } else if (!folder.hasCommit && folder.entries > 0) {
      const { response } = await dialog.showMessageBox(win, {
        type: 'question',
        title: 'zm-baton',
        message: `${name} 폴더를 프로젝트로 더한다. 첫 커밋에 무엇을 넣을까?`,
        detail: `이 폴더에는 아직 커밋이 없고 항목이 ${folder.entries}개 있다.\n\n파일을 모두 넣으면:\n${steps('files')}\n\n빈 첫 커밋이면:\n${steps('empty')}\n  파일은 그대로 남지만, 커밋하기 전까지 개발 워크스페이스의 작업 트리에는 나오지 않는다.`,
        buttons: ['파일을 모두 넣어 첫 커밋', '빈 첫 커밋', '그만두기'],
        defaultId: 0,
        cancelId: 2,
        noLink: true,
      });
      if (response === 2 || win.isDestroyed()) return;
      first = response === 0 ? 'files' : 'empty';
    } else {
      const { response } = await dialog.showMessageBox(win, {
        type: 'question',
        title: 'zm-baton',
        message: `${name} 폴더를 프로젝트로 더한다`,
        detail: `앱이 다음을 한다.\n${steps('empty')}`,
        buttons: ['더하기', '그만두기'],
        defaultId: 0,
        cancelId: 1,
        noLink: true,
      });
      if (response !== 0 || win.isDestroyed()) return;
    }
    // A refusal by `repo add` or the server leaves what was made and says so (project.ts addProject).
    const { root, said } = await addProject(folder, first, cli);
    const origin = windowOrigins.get(win);
    let adeLine = '';
    if (origin && mainWin === win) {
      try {
        await ade().ensure(origin);
        adeLine = '개발 워크스페이스의 ADE도 켜 두었다.';
      } catch (err) {
        adeLine = `개발 워크스페이스의 ADE는 켜지 못했다: ${problem(err)}`;
      }
    }
    note(
      'info',
      `${basename(root)}을(를) 프로젝트로 더했다`,
      `${said}\n\n왼쪽 메뉴의 「개발 워크스페이스」에서 이 저장소를 고르면 Claude·Codex·셸 탭을 연다.${adeLine ? `\n${adeLine}` : ''}`,
    );
  } catch (err) {
    note('warning', '프로젝트 폴더를 더하지 못했다', problem(err));
  } finally {
    addingFolder = false;
  }
}

function setMenu() {
  Menu.setApplicationMenu(
    Menu.buildFromTemplate([
      {
        label: 'zm-baton',
        submenu: [
          { label: '프로젝트 폴더 더하기…', click: () => void addProjectFolder() },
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

// One app at a time for the same user data: a second start shows the first app's window instead. Two
// apps would each keep an ADE on the same port (DEC-0281 4항).
const firstApp = checkFile ? true : app.requestSingleInstanceLock();
if (!firstApp) app.quit();
app.on('second-instance', () => {
  if (mainWin && !mainWin.isDestroyed()) {
    if (mainWin.isMinimized()) mainWin.restore();
    mainWin.focus();
  }
});

app.whenReady().then(() => {
  if (!firstApp) return;
  if (checkFile) return runCheck(checkFile);
  handleSetupRequests();
  handleServerRequests();
  return start();
});

// An ADE this app started ends with the app, and the terminals in it too (DEC-0281 4항).
app.on('will-quit', () => keeper?.stopNow());

// A window is open at every moment of a server change (the next opens before the last closes), so no
// windows left means the person closed the app.
app.on('window-all-closed', () => app.quit());
