// 「프로젝트 폴더 더하기…」 apart from Electron, so a test can run it with Node alone (zm-docs DEC-0281):
// make a folder a Git repository with a first commit if it is not one yet, then register it with the
// zm-baton command (`zm-baton repo add`), the same way a person does in a terminal. The app never
// writes the repository list or calls the server for this itself.
import { execFile } from 'node:child_process';
import { closeSync, copyFileSync, existsSync, fstatSync, lstatSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, readlinkSync, realpathSync, renameSync, rmdirSync, rmSync, writeFileSync } from 'node:fs';
import type { BigIntStats } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { basename, dirname, isAbsolute, join, parse, posix, relative, resolve, sep, win32 } from 'node:path';

/** What a command printed and how it ended. A command that could not start at all is thrown (ENOENT). */
export type Ran = { code: number; stdout: string; stderr: string };
export type Run = (file: string, args: string[], opts?: { cwd?: string; input?: string; env?: Record<string, string> }) => Promise<Ran>;

/** Runs a program without a shell and without a window; output is read as UTF-8. */
/**
 * Git's variables that point it at another repository, index, object store or configuration than the
 * folder's own (`git rev-parse --local-env-vars`, Git 2.53). The app works on the folder the person
 * picked, as Git does by default, so it never passes them on to what it runs (Git, the zm-baton command).
 */
const LOCAL_GIT_ENV = [
  'GIT_ALTERNATE_OBJECT_DIRECTORIES',
  'GIT_CONFIG',
  'GIT_CONFIG_PARAMETERS',
  'GIT_CONFIG_COUNT',
  'GIT_OBJECT_DIRECTORY',
  'GIT_DIR',
  'GIT_WORK_TREE',
  'GIT_IMPLICIT_WORK_TREE',
  'GIT_GRAFT_FILE',
  'GIT_INDEX_FILE',
  'GIT_NO_REPLACE_OBJECTS',
  'GIT_REPLACE_REF_BASE',
  'GIT_PREFIX',
  'GIT_SHALLOW_FILE',
  'GIT_COMMON_DIR',
];
// Windows reads environment names in any letter case.
const isLocalGitEnv = (name: string, platform = process.platform) => LOCAL_GIT_ENV.includes(platform === 'win32' ? name.toUpperCase() : name);

/**
 * The environment for what the app starts (Git, the zm-baton command, the ADE): the app's own, without
 * LOCAL_GIT_ENV. What the app starts then works on the folders it is given, as Git does by default.
 */
export function gitFreeEnv(env: NodeJS.ProcessEnv = process.env, platform = process.platform): NodeJS.ProcessEnv {
  const out: NodeJS.ProcessEnv = {};
  for (const [k, v] of Object.entries(env)) if (!isLocalGitEnv(k, platform)) out[k] = v;
  return out;
}

/** The variables of LOCAL_GIT_ENV the app was started with, by the names it got them under. */
export function inheritedGitEnv(env: NodeJS.ProcessEnv = process.env, platform = process.platform): string[] {
  return Object.keys(env).filter((k) => env[k] !== undefined && isLocalGitEnv(k, platform)).sort();
}

export const run: Run = (file, args, opts = {}) =>
  new Promise((done, fail) => {
    const child = execFile(
      file,
      args,
      { cwd: opts.cwd, windowsHide: true, timeout: 120_000, maxBuffer: 8 * 1024 * 1024, encoding: 'utf8', env: { ...gitFreeEnv(), GIT_TERMINAL_PROMPT: '0', ...opts.env } },
      (err, stdout, stderr) => {
        const e = err as (NodeJS.ErrnoException & { code?: string | number }) | null;
        if (e && typeof e.code === 'string') return fail(e); // ENOENT and the like: it never ran
        done({ code: e ? (typeof e.code === 'number' ? e.code : 1) : 0, stdout: String(stdout), stderr: String(stderr) });
      },
    );
    // Nothing waits on a person typing: stdin gets the input, if any, and ends. A program that ends
    // before reading it closes the pipe (EPIPE; EOF on Windows): its exit code says how it went.
    child.stdin?.on('error', (err: NodeJS.ErrnoException) => {
      if (err.code !== 'EPIPE' && err.code !== 'EOF') fail(err);
    });
    child.stdin?.end(opts.input ?? '');
  });

/** The zm-baton command: ZM_BATON_CLI, else the first on PATH, else where the install guide puts it. Paths follow `platform`. */
export function findCli(env: NodeJS.ProcessEnv = process.env, exists: (p: string) => boolean = existsSync, platform = process.platform): string | null {
  const P = platform === 'win32' ? win32 : posix;
  const exe = platform === 'win32' ? 'zm-baton.exe' : 'zm-baton';
  if (env.ZM_BATON_CLI) return exists(env.ZM_BATON_CLI) ? env.ZM_BATON_CLI : null;
  for (const d of (env.PATH ?? env.Path ?? '').split(P.delimiter)) {
    if (d.trim() && exists(P.join(d.trim(), exe))) return P.join(d.trim(), exe);
  }
  if (platform === 'win32' && env.LOCALAPPDATA) {
    const p = P.join(env.LOCALAPPDATA, 'zm-baton', 'bin', exe);
    if (exists(p)) return p;
  }
  return null;
}

const real = (p: string) => {
  try {
    return realpathSync.native(p);
  } catch {
    return resolve(p);
  }
};

const fold = (p: string) => (process.platform === 'win32' ? p.toLowerCase() : p);

/** `p` is `root` or inside it, judged by whole path parts: `..project` under root is inside, `../x` is not. */
export function within(p: string, root: string): boolean {
  const rel = relative(fold(root), fold(p));
  if (rel === '') return true;
  if (isAbsolute(rel)) return false;
  return rel.split(sep)[0] !== '..';
}

/** The temp folders the zm-baton command refuses (its TempDirs): the OS one, TMP, TEMP and TMPDIR. */
export function tempDirs(env: NodeJS.ProcessEnv = process.env): string[] {
  return [tmpdir(), env.TMP, env.TEMP, env.TMPDIR].filter((t): t is string => !!t);
}

/**
 * Why a folder must not become a project, or null. A home folder or a drive's top folder would put
 * everything under it in one repository; the zm-baton command refuses temp folders, so they are refused
 * here before anything is made in them. Both the folder picked and the repository it is in are checked.
 */
/**
 * A first or last character that JavaScript, Go (the zm-baton command) or Kotlin (the server) may drop as
 * space: control characters, Unicode spaces, line and paragraph separators, U+180E and U+FEFF. The three
 * disagree on which of these they drop, so a name with none of them at either end is read the same by all.
 */
const edgeSpace = /^[\p{Cc}\p{Zs}\p{Zl}\p{Zp}\u{180E}\u{FEFF}]|[\p{Cc}\p{Zs}\p{Zl}\p{Zp}\u{180E}\u{FEFF}]$/u;

export function refuseFolder(dir: string, opts: { home?: string; temps?: string[] } = {}): string | null {
  const p = real(dir);
  // Tools on the way (Git output, form fields, query strings) often drop the space around a value; a
  // folder name that starts or ends in one could turn into another folder's name.
  // Folder names as this OS separates them: on Linux and macOS a backslash is part of a name.
  const spaced = p.split(sep === '/' ? '/' : /[\\/]/).find((part) => edgeSpace.test(part));
  if (spaced !== undefined) {
    return `폴더 이름 「${spaced}」의 앞이나 뒤에 공백이나 제어 문자가 있다(보이지 않는 문자도 포함). zm-baton은 이런 경로의 폴더를 프로젝트로 받지 않는다. 이름을 바꾼 뒤 다시 고른다`;
  }
  const top = parse(p).root;
  if (fold(top) === fold(p) || fold(top) === fold(`${p}${sep}`)) {
    return `드라이브 맨 위 폴더(${p})는 프로젝트 폴더로 쓰지 않는다. 그 안에 프로젝트 폴더를 만들어 고른다`;
  }
  const home = real(opts.home ?? homedir());
  if (fold(p) === fold(home)) {
    return `사용자 폴더(${p})는 프로젝트 폴더로 쓰지 않는다. 그 안에 프로젝트 폴더를 만들어 고른다`;
  }
  for (const t of opts.temps ?? tempDirs()) {
    if (within(p, real(t))) return `임시 폴더(${real(t)}) 안은 zm-baton이 저장소로 받지 않는다. 다른 곳의 폴더를 고른다`;
  }
  return null;
}

/**
 * Why `name` cannot be a repository name, or null. The name is the repository's folder name; the server
 * keeps its trimmed form of 1-100 characters without a slash, a backslash or a colon (server
 * Delegations.addRepository). A name with space or control characters at an end is refused too, so the
 * trimming cannot differ (see edgeSpace). `zm-baton repo add` checks the same. Checked before anything is made.
 */
/** The worktree folder `zm-baton repo add` makes beside the repository by default is `<name>-zm-baton-runs`. */
const RUNS = '-zm-baton-runs';

export function refuseRepoName(name: string, platform: NodeJS.Platform = process.platform): string | null {
  if (!name || name.length > 100 || /[\\/:]/.test(name) || edgeSpace.test(name)) {
    return `폴더 이름 「${name}」은 zm-baton 서버가 저장소 이름으로 받지 않는다. 1~100자이고, 「/」·「\\」·「:」가 없고, 앞뒤에 공백이나 제어 문자가 없어야 한다. 폴더 이름을 바꾼 뒤 다시 고른다`;
  }
  // Linux file systems (ext4, XFS, Btrfs) take a folder name of up to 255 bytes: the worktree folder
  // beside must fit too, or `repo add` fails after the first commit. Windows (255 UTF-16 units) and
  // macOS (APFS: 255 characters) count characters, and a name the server takes always fits there.
  if (platform === 'linux' && Buffer.byteLength(`${name}${RUNS}`, 'utf8') > 255) {
    return `폴더 이름 「${name}」이 길어 그 옆에 둘 작업 트리 폴더(「${name}${RUNS}」)를 만들 수 없다. 이 PC에서는 폴더 이름을 UTF-8로 ${255 - RUNS.length}바이트까지 쓴다. 이름을 줄인 뒤 다시 고른다`;
  }
  return null;
}

/** The name the repository will be registered under: its real folder's name, as Git reports it (a junction or link resolved). */
export function repoName(f: Folder): string {
  return basename(f.root ?? real(f.dir));
}

/**
 * A folder as found: the repository it is in (null if none), whether that has a commit, how many entries
 * are waiting, and why 「파일을 모두 넣어」 would not do what it says here (empty when it would).
 */
export type Folder = { dir: string; root: string | null; hasCommit: boolean; entries: number; notAllFiles: string[] };

const lines = (s: string) => s.split(/\r?\n/).filter((l) => l.trim() !== '');
/** One path or name Git printed on its own line: only the line break goes. A name may end in a space. */
const printed = (s: string) => (s.endsWith('\n') ? s.slice(0, -1) : s);
const names = (s: string) => s.split('\0').filter((l) => l !== '');

/** Git's own words for a failure, short enough for a note. */
function said(r: Ran): string {
  const t = (r.stderr || r.stdout).trim();
  return t.length > 600 ? `${t.slice(0, 600)}…` : t;
}

const some = (list: string[]) => (list.length > 5 ? `${list.slice(0, 5).join(', ')} 외 ${list.length - 5}개` : list.join(', '));

/**
 * What would make 「파일을 모두 넣어」 commit something it does not say: a Git repository inside the folder,
 * found or already staged (Git would keep only its commit number, not its files), and files staged
 * earlier that .gitignore now names (`git add -A` keeps them). A folder that is no repository yet is read
 * through a Git folder of its own in the temp folder, so nothing is made in it.
 */
export async function notAllFiles(dir: string, root: string | null, git: Run = run, pinnedAt?: string[]): Promise<string[]> {
  let scratch: string | null = null;
  try {
    let at: string[];
    if (root) {
      at = pinnedAt ?? ['-C', root];
    } else {
      scratch = mkdtempSync(join(tmpdir(), 'zm-baton-look-'));
      const init = await git('git', ['init', '-q', '--bare', scratch]);
      if (init.code !== 0) throw new Error(`Git이 이 폴더를 읽지 못했다: ${said(init)}`);
      at = [`--git-dir=${scratch}`, `--work-tree=${dir}`];
    }
    const others = await git('git', [...at, 'ls-files', '--others', '--exclude-standard', '-z']);
    if (others.code !== 0) throw new Error(`Git이 이 폴더의 파일을 읽지 못했다: ${said(others)}`);
    const nested = names(others.stdout).filter((n) => n.endsWith('/'));
    if (root) {
      // A repository staged already sits in the index as a gitlink (mode 160000), not among the others.
      const stage = await git('git', [...at, 'ls-files', '--stage', '-z']);
      if (stage.code !== 0) throw new Error(`Git이 스테이징한 파일을 읽지 못했다: ${said(stage)}`);
      for (const e of names(stage.stdout)) {
        // "<mode> <object> <stage>\t<path>": the path is everything after the first tab, line breaks too.
        const tab = e.indexOf('\t');
        if (tab > 0 && e.slice(0, tab).startsWith('160000 ')) nested.push(`${e.slice(tab + 1)}/`);
      }
    }
    const problems: string[] = [];
    if (nested.length) problems.push(`안에 Git 저장소가 있다(${some(nested)}). 그 파일은 커밋에 들어가지 않고 그 저장소의 커밋 번호만 들어간다`);
    const inherited = inheritedGitEnv();
    if (inherited.length) {
      problems.push(
        `앱이 Git의 저장소·스테이징 위치를 바꾸는 환경 변수(${inherited.join(', ')})를 물려받았다. 앱은 그것을 쓰지 않으므로, 그 변수를 쓰는 터미널의 Git이 보는 스테이징과 앱이 넣을 파일이 다를 수 있다`,
      );
    }
    if (root) {
      const gitDir = await git('git', [...at, 'rev-parse', '--absolute-git-dir']);
      if (gitDir.code !== 0) throw new Error(`Git이 이 저장소의 Git 폴더를 읽지 못했다: ${said(gitDir)}`);
      const inside = gitDirInside(root, printed(gitDir.stdout));
      if (inside) problems.push(`Git 관리 폴더(${inside})가 이 폴더 안에 다른 이름으로 있다. Git은 그 안의 파일도 커밋할 파일로 본다`);
    }
    if (root) {
      const ignored = await git('git', [...at, 'ls-files', '--cached', '--ignored', '--exclude-standard', '-z']);
      if (ignored.code !== 0) throw new Error(`Git이 스테이징한 파일을 읽지 못했다: ${said(ignored)}`);
      const staged = names(ignored.stdout);
      if (staged.length) problems.push(`이미 스테이징한 파일 중 .gitignore에 적힌 것이 있다(${some(staged)}). 그것도 커밋에 들어간다`);
    }
    return problems;
  } finally {
    if (scratch) rmSync(scratch, { recursive: true, force: true });
  }
}

/**
 * The Git folder's path inside the project ("/" separated) when it is kept there under another name than
 * `.git` (`git init --separate-git-dir <folder in the project>`); null when it is `.git` or outside.
 * Git skips only folders named `.git`, so `git add -A` would put Git's own files into the commit.
 */
function gitDirInside(root: string, gitDir: string): string | null {
  const rel = relative(resolve(root), resolve(gitDir));
  if (!rel || rel === '..' || rel.startsWith(`..${sep}`) || isAbsolute(rel)) return null;
  const first = rel.split(sep)[0];
  const folds = process.platform === 'win32' || process.platform === 'darwin';
  if (first === '.git' || (folds && first.toLowerCase() === '.git')) return null;
  return rel.split(sep).join('/');
}

export async function inspectFolder(dir: string, git: Run = run): Promise<Folder> {
  const top = await git('git', ['-C', dir, 'rev-parse', '--show-toplevel']);
  if (top.code !== 0) {
    if (!/not a git repository/i.test(top.stderr)) throw new Error(`Git이 이 폴더를 읽지 못했다: ${said(top)}`);
    const entries = readdirSync(dir).length;
    return { dir, root: null, hasCommit: false, entries, notAllFiles: entries ? await notAllFiles(dir, null, git) : [] };
  }
  const root = resolve(printed(top.stdout));
  const head = await git('git', ['-C', root, 'rev-parse', '--verify', '--quiet', 'HEAD']);
  if (head.code === 0) return { dir, root, hasCommit: true, entries: 0, notAllFiles: [] };
  const status = await git('git', ['-C', root, 'status', '--porcelain', '--untracked-files=normal']);
  if (status.code !== 0) throw new Error(`Git이 이 저장소의 상태를 읽지 못했다: ${said(status)}`);
  const entries = lines(status.stdout).length;
  return { dir, root, hasCommit: false, entries, notAllFiles: entries ? await notAllFiles(dir, root, git) : [] };
}

/** How the first commit is made when one is needed. `files` takes everything .gitignore lets in; `empty` takes nothing. */
export type FirstCommit = 'files' | 'empty';

/** The steps the app will take, to show before it starts. */
export function plan(f: Folder, first: FirstCommit): string[] {
  const steps: string[] = [];
  if (!f.root) steps.push('Git 저장소로 만든다(git init, 브랜치 main)');
  else if (resolve(f.root).toLowerCase() !== resolve(f.dir).toLowerCase()) steps.push(`고른 폴더가 들어 있는 저장소 ${f.root} 전체를 쓴다`);
  if (!f.hasCommit) steps.push(first === 'files' ? `첫 커밋에 이 폴더의 파일을 모두 넣는다(.gitignore에 적힌 것은 빼고, 지금 항목 ${f.entries}개)` : '빈 첫 커밋을 남긴다(파일은 커밋하지 않는다)');
  steps.push('이 PC의 저장소로 등록한다(zm-baton repo add)');
  return steps;
}

function commitProblem(r: Ran): Error {
  if (/tell me who you are|empty ident|unable to auto-detect email/i.test(r.stderr)) {
    return new Error('Git에 커밋할 사람의 이름과 메일이 없어 첫 커밋을 남기지 못했다. Git 설정(user.name, user.email)을 한 번 해 둔 뒤 다시 더한다');
  }
  return new Error(`첫 커밋을 남기지 못했다: ${said(r)}`);
}

const message = (root: string) => `chore: start ${basename(root)} with zm-baton`;

/** The folder's repository is not the one the person was asked about any more. */
function changedMeanwhile(): Error {
  return new Error(
    '고른 뒤 이 폴더의 Git 저장소가 바뀌었다. 그사이 저장소가 생겼거나, 이 폴더가 다른 저장소 안에 들게 되었다. 앱은 아무것도 바꾸지 않았다. 폴더를 다시 고른다',
  );
}

/** A repository named by its top folder and its own Git folder. */
type Pin = { root: string; gitDir: string };

/**
 * The repository that contains `dir`, read in one Git call (its top folder and its Git folder together),
 * or null when there is none.
 */
async function locate(dir: string, git: Run): Promise<Pin | null> {
  const r = await git('git', ['-C', dir, 'rev-parse', '--show-toplevel', '--absolute-git-dir']);
  if (r.code !== 0) {
    if (/not a git repository/i.test(r.stderr)) return null;
    throw new Error(`Git이 이 폴더를 읽지 못했다: ${said(r)}`);
  }
  const lines = r.stdout.split('\n');
  if (lines.length !== 3 || lines[2] !== '' || !lines[0] || !lines[1]) {
    throw new Error('Git이 알려 준 저장소 경로에 줄바꿈이 있어 이 폴더를 다룰 수 없다');
  }
  return { root: resolve(lines[0]), gitDir: resolve(lines[1]) };
}

/**
 * Git options that name the repository outright. Git then never looks for one: if its Git folder is
 * moved meanwhile, the call fails instead of finding another repository above.
 */
const pinned = (p: Pin, at = p.root) => ['-C', at, `--git-dir=${p.gitDir}`, `--work-tree=${at}`];

/**
 * Makes `f` a repository with a commit, as plan() said. Returns the repository's top folder.
 *
 * The person may change the folder while the app asks, or while it works. So:
 * 1. Before changing anything the folder is read again, its top folder and Git folder in one Git call;
 *    when its repository is not the one asked about (one appeared, or the folder is now inside
 *    another), nothing is changed. From here every Git call names that Git folder (pinned()).
 * 2. A commit made meanwhile (the person committed while the app asked) is the first commit: nothing
 *    else is checked or changed, and it is registered.
 * 3. Who commits (Git's name and mail) is checked, and for `files`, what notAllFiles() names.
 * 4. A new repository: the app makes `.git` itself with one mkdir that fails if anything is there, and
 *    `git init` fills it. From here every Git call names that `.git`. A commit that appeared meanwhile
 *    is used as the first commit.
 * 5. `files`: see filesTree(). `empty`: an empty tree; the index is not touched.
 * 6. The commit is set on the branch only if the branch still has none.
 */
export async function prepare(f: Folder, first: FirstCommit, git: Run = run): Promise<string> {
  if (f.hasCommit && f.root) return f.root;
  const now = await locate(f.dir, git);
  if ((now?.root ?? null) !== f.root) throw changedMeanwhile();
  if (now) {
    const made = await git('git', [...pinned(now), 'rev-parse', '--verify', '--quiet', 'HEAD']);
    if (made.code === 0) return now.root;
  }
  const at = now ? pinned(now) : ['-C', f.dir];
  for (const v of ['GIT_AUTHOR_IDENT', 'GIT_COMMITTER_IDENT']) {
    const who = await git('git', [...at, 'var', v]);
    if (who.code !== 0) throw commitProblem(who);
  }
  if (first === 'files') {
    const problems = await notAllFiles(f.dir, f.root, git, now ? pinned(now) : undefined);
    if (problems.length) throw new Error(`파일을 모두 넣지 않았다. ${problems.join(' ')}. 빈 첫 커밋을 고르거나 직접 커밋한다`);
  }
  let pin = now;
  if (!pin) {
    const dotGit = join(f.dir, '.git');
    try {
      mkdirSync(dotGit);
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === 'EEXIST') throw changedMeanwhile();
      throw new Error(`Git 저장소로 만들지 못했다: ${(err as Error).message}`);
    }
    const init = await git('git', ['-C', f.dir, 'init', '-b', 'main']);
    if (init.code !== 0) {
      try {
        rmdirSync(dotGit); // only while it is still the empty folder made above
      } catch {
        // something is in it: leave it
      }
      throw new Error(`Git 저장소로 만들지 못했다: ${said(init)}`);
    }
    pin = { root: resolve(f.dir), gitDir: resolve(dotGit) };
  }
  const head = await git('git', [...pinned(pin), 'rev-parse', '--verify', '--quiet', 'HEAD']);
  if (head.code === 0) return pin.root; // someone committed meanwhile: that commit will do
  if (first === 'files') {
    await filesTree(pin, git);
  } else {
    const tree = await git('git', [...pinned(pin), 'mktree'], { input: '' });
    if (tree.code !== 0) throw commitProblem(tree);
    await firstCommit(pin, tree.stdout.trim(), git);
  }
  return pin.root;
}

/** Makes the first commit of `tree` and sets it on the branch, only if the branch still has none. */
async function firstCommit(pin: Pin, tree: string, git: Run): Promise<void> {
  const commit = await git('git', [...pinned(pin), 'commit-tree', tree, '-m', message(pin.root)]);
  if (commit.code !== 0) throw commitProblem(commit);
  const ref = await git('git', [...pinned(pin), 'symbolic-ref', '-q', 'HEAD']);
  const name = ref.code === 0 && printed(ref.stdout) ? printed(ref.stdout) : 'refs/heads/main';
  // The old value "" makes this fail if the branch got a commit meanwhile instead of replacing it.
  const set = await git('git', [...pinned(pin), 'update-ref', name, commit.stdout.trim(), '']);
  if (set.code !== 0) throw new Error(`첫 커밋을 브랜치에 걸지 못했다: ${said(set)}`);
}

/**
 * 「파일을 모두 넣어」 without a moment in which the person's staging can be lost or slip into the commit:
 * 1. The app makes a folder of its own inside the Git folder (Git never adds what is there, and it is a
 *    new folder nobody else uses). If that fails, nothing else is done.
 * 2. It takes Git's own lock on the index (`index.lock`, made only if it is not there). While the app
 *    holds it, every Git command that would change the index fails, as with any Git command.
 * 3. It copies the index into its folder and runs `git add -A` and `git write-tree` on the copy.
 * 4. It checks the tree it would commit, by the tree's own content: no repository inside (mode 160000),
 *    and no file that the tree's own `.gitignore` files name. If there is, it stops: no commit, the
 *    index as it was.
 * 5. It makes the first commit of that tree.
 * 6. The copy becomes the index the way Git does it: written into `index.lock`, which is renamed over
 *    `index`. When anything fails, the lock goes and the index is as it was; if that is after the commit,
 *    the message says the commit is there and how to bring the staging in line (`git reset`).
 * 7. At the end the app removes its lock (while it still holds one) and its folder, each only where the
 *    file it made is (the same file id; links are not followed). If the Git folder was moved meanwhile,
 *    both went with it: the app learns where through its open lock (Linux: /proc/self/fd, macOS: lsof)
 *    and removes them there; if it cannot tell, the message names what is left. (Windows does not let a
 *    folder move while a file in it is open.) After success only the folder can be left, if the Git folder moved right
 *    after the index was replaced; Git does not read it.
 */
async function filesTree(pin: Pin, git: Run): Promise<void> {
  const where = await git('git', [...pinned(pin), 'rev-parse', '--git-path', 'index']);
  if (where.code !== 0) throw new Error(`Git의 스테이징 파일을 찾지 못했다: ${said(where)}`);
  const index = resolve(pin.root, printed(where.stdout));
  const inGitDir = relative(pin.gitDir, index);
  if (!inGitDir || inGitDir === '..' || inGitDir.startsWith(`..${sep}`) || isAbsolute(inGitDir)) {
    // Its lock and the app's folder would sit where `git add -A` takes them into the commit.
    throw new Error(`Git의 스테이징 파일(${index})이 Git 폴더 밖에 있다. 파일을 모두 넣지 않았다. 빈 첫 커밋을 고르거나 직접 커밋한다`);
  }
  const lock = `${index}.lock`;
  let scratch: string;
  try {
    scratch = mkdtempSync(join(pin.gitDir, 'zm-baton-'));
  } catch (err) {
    throw new Error(`Git 폴더 안에 작업 폴더를 만들지 못했다: ${(err as Error).message}`);
  }
  const ownScratch = lstatSync(scratch, { bigint: true });
  let fd: number | null = null; // the app's index.lock, open
  let held = false; // the app's index.lock is there to remove
  let ownLock: BigIntStats | null = null;
  let failure: unknown = null;
  try {
    try {
      fd = openSync(lock, 'wx');
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === 'EEXIST') {
        throw new Error(`Git이 이 저장소에서 다른 일을 하고 있다(${lock}이 있다). 그 일이 끝난 뒤 다시 더한다`);
      }
      throw new Error(`Git의 스테이징 파일을 잠그지 못했다: ${(err as Error).message}`);
    }
    held = true;
    ownLock = fstatSync(fd, { bigint: true });
    {
      const copy = join(scratch, 'index');
      if (existsSync(index)) copyFileSync(index, copy);
      const env = { GIT_INDEX_FILE: copy };
      const add = await git('git', [...pinned(pin), 'add', '-A'], { env });
      if (add.code !== 0) throw new Error(`파일을 커밋에 넣지 못했다: ${said(add)}`);
      const tree = await git('git', [...pinned(pin), 'write-tree'], { env });
      if (tree.code !== 0) throw commitProblem(tree);
      const problems = await treeProblems(pin, scratch, tree.stdout.trim(), git);
      if (problems.length) throw new Error(`파일을 모두 넣지 않았다. ${problems.join(' ')}. 빈 첫 커밋을 고르거나 직접 커밋한다`);
      await firstCommit(pin, tree.stdout.trim(), git);
      try {
        writeFileSync(fd, readFileSync(copy));
        closeSync(fd);
        fd = null;
        renameSync(lock, index);
        held = false;
      } catch (err) {
        throw new Error(
          `첫 커밋은 만들었지만 스테이징을 그 커밋에 맞추지 못했다: ${(err as Error).message}. 스테이징은 앞의 상태 그대로다. 이 폴더에서 「git reset」을 하면 커밋에 맞춰진다`,
        );
      }
    }
  } catch (err) {
    failure = err;
  }
  // 7. Remove what the app made, only where it is now.
  const left: string[] = [];
  let movedGitDir: string | null = null;
  if (held) {
    let at: string | null = !ownLock || isOwn(lock, ownLock) ? lock : null;
    if (!at && ownLock && fd !== null) {
      const now = await whereOpen(fd);
      if (now && isOwn(now, ownLock)) {
        at = now;
        if (dirname(index) === pin.gitDir) movedGitDir = dirname(now);
      }
    }
    if (fd !== null) closeSync(fd);
    if (at) rmSync(at, { force: true });
    else left.push(`잠금 파일(${basename(lock)})`);
  } else if (fd !== null) {
    closeSync(fd);
  }
  const moved = movedGitDir ? join(movedGitDir, basename(scratch)) : null;
  const dir = isOwn(scratch, ownScratch) ? scratch : moved && isOwn(moved, ownScratch) ? moved : null;
  if (dir) rmSync(dir, { recursive: true, force: true });
  else left.push(`작업 폴더(${basename(scratch)})`);
  if (failure === null) return;
  if (!left.length) throw failure;
  throw new Error(
    `${(failure as Error).message}\n\n앱이 Git 폴더 안에 만든 것 중 제자리에 없어 지우지 못한 것이 있다: ${left.join(', ')}. 그사이 Git 폴더(.git)를 옮겼다면 옮긴 곳에 남아 있다. .git을 되돌린 뒤 그것을 지운다. 잠금 파일이 남아 있으면 Git이 스테이징을 바꾸지 못한다`,
  );
}

/** Is the file at `path` the one the app made (the same file id)? A link at `path` is not followed. */
function isOwn(path: string, own: BigIntStats): boolean {
  const st = lstatSync(path, { bigint: true, throwIfNoEntry: false });
  return !!st && st.ino === own.ino && st.dev === own.dev;
}

/**
 * Where an open file of this process is now: Linux through /proc/self/fd, macOS through lsof (part of
 * macOS). null elsewhere or when it cannot tell. The caller checks the file id there before using it.
 */
async function whereOpen(fd: number, exec: Run = run): Promise<string | null> {
  if (process.platform === 'linux') {
    try {
      return readlinkSync(`/proc/self/fd/${fd}`);
    } catch {
      return null;
    }
  }
  if (process.platform === 'darwin') {
    // -F n prints one field per line; the path is the line that starts with "n".
    let r: Ran;
    try {
      r = await exec('/usr/sbin/lsof', ['-a', '-p', String(process.pid), '-d', String(fd), '-F', 'n']);
    } catch {
      return null; // lsof did not run: the message names what is left
    }
    const line = r.code === 0 ? r.stdout.split('\n').find((l) => l.startsWith('n')) : undefined;
    return line ? line.slice(1) : null;
  }
  return null;
}

/**
 * What in `tree` 「파일을 모두 넣어」 does not promise: a repository inside, or a file that the tree's own
 * `.gitignore` files name. The rules are taken from the tree, not from the folder, so what is checked
 * is what would be committed: the tree's `.gitignore` files are written into a folder of the app's
 * (inside `scratch`), and Git checks the paths there.
 */
async function treeProblems(pin: Pin, scratch: string, tree: string, git: Run): Promise<string[]> {
  const ls = await git('git', [...pinned(pin), 'ls-tree', '-r', '-z', tree]);
  if (ls.code !== 0) throw new Error(`Git이 커밋할 파일 목록을 읽지 못했다: ${said(ls)}`);
  const nested: string[] = [];
  const files: string[] = [];
  const rules: string[] = [];
  for (const e of names(ls.stdout)) {
    // "<mode> <type> <object>\t<path>": the path is everything after the first tab.
    const tab = e.indexOf('\t');
    if (tab < 0) continue;
    const path = e.slice(tab + 1);
    if (e.startsWith('160000 ')) {
      nested.push(path);
      continue;
    }
    files.push(path);
    // Any letter case: where the folder ignores case (Windows, macOS), Git reads `.GITIGNORE` as the rules
    // file. Written into the app's folder on the same disk, it is read there just as Git reads it here.
    if (path.slice(path.lastIndexOf('/') + 1).toLowerCase() === '.gitignore' && !e.startsWith('120000 ')) rules.push(path);
  }
  const problems: string[] = [];
  if (nested.length) problems.push(`안에 Git 저장소가 있다(${some(nested.map((n) => `${n}/`))}). 그 파일은 커밋에 들어가지 않고 그 저장소의 커밋 번호만 들어간다`);
  if (files.length) {
    const wt = join(scratch, 'rules');
    mkdirSync(wt);
    const at = pinned(pin, wt);
    const env = { GIT_INDEX_FILE: join(scratch, 'rules-index') };
    if (rules.length) {
      const read = await git('git', [...at, 'read-tree', tree], { env });
      if (read.code !== 0) throw new Error(`Git이 커밋할 .gitignore를 읽지 못했다: ${said(read)}`);
      const out = await git('git', [...at, 'checkout-index', '-z', '--stdin'], { env, input: `${rules.join('\0')}\0` });
      if (out.code !== 0) throw new Error(`Git이 커밋할 .gitignore를 꺼내지 못했다: ${said(out)}`);
    }
    const ignored = await git('git', [...at, 'check-ignore', '--no-index', '-z', '--stdin'], { input: `${files.join('\0')}\0` });
    if (ignored.code === 0) problems.push(`커밋할 파일 중 .gitignore에 적힌 것이 있다(${some(names(ignored.stdout))})`);
    else if (ignored.code !== 1) throw new Error(`Git이 .gitignore를 읽지 못했다: ${said(ignored)}`);
  }
  return problems;
}

/**
 * prepare() then register(). When registering fails (the command, the server, the disk), nothing is
 * taken back and the message says the folder's repository and commit stay: taking back could take a
 * commit, a branch or staging the person made meanwhile along with it. Adding the same folder again only
 * registers it: the first commit, and so the repository's key, is the same.
 */
export async function addProject(
  f: Folder,
  first: FirstCommit,
  cli: string,
  git: Run = run,
  exec: Run = run,
): Promise<{ root: string; said: string }> {
  const root = await prepare(f, first, git);
  try {
    return { root, said: await register(cli, root, exec) };
  } catch (err) {
    if (f.hasCommit) throw err;
    throw new Error(`${(err as Error).message}\n\n이 폴더의 Git 저장소와 커밋은 그대로 있다. 앱은 등록에 실패해도 아무것도 지우지 않는다. 원인을 고친 뒤 같은 폴더를 다시 더하면 등록만 한다`);
  }
}

/** `zm-baton repo add <root>`; what it printed, or its own error. */
export async function register(cli: string, root: string, exec: Run = run): Promise<string> {
  // --top: the command registers `root` only if it is still its repository's top folder when it looks.
  const r = await exec(cli, ['repo', 'add', '--top', root]);
  if (r.code !== 0 && /flag provided but not defined: -top/.test(r.stderr)) {
    throw new Error('설치된 zm-baton 명령이 이 앱보다 오래되어 저장소를 등록하지 못했다. zm-baton 명령을 새로 설치한 뒤 다시 더한다');
  }
  if (r.code !== 0) throw new Error(`저장소를 등록하지 못했다: ${said(r)}`);
  return r.stdout.trim();
}
