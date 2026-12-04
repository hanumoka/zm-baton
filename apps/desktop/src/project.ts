// 「프로젝트 폴더 더하기…」 apart from Electron, so a test can run it with Node alone (zm-docs DEC-0281):
// make a folder a Git repository with a first commit if it is not one yet, then register it with the
// zm-baton command (`zm-baton repo add`), the same way a person does in a terminal. The app never
// writes the repository list or calls the server for this itself.
import { execFile } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { basename, isAbsolute, join, parse, posix, relative, resolve, sep, win32 } from 'node:path';

/** What a command printed and how it ended. A command that could not start at all is thrown (ENOENT). */
export type Ran = { code: number; stdout: string; stderr: string };
export type Run = (file: string, args: string[], opts?: { cwd?: string; input?: string }) => Promise<Ran>;

/** Runs a program without a shell and without a window; output is read as UTF-8. */
export const run: Run = (file, args, opts = {}) =>
  new Promise((done, fail) => {
    const child = execFile(
      file,
      args,
      { cwd: opts.cwd, windowsHide: true, timeout: 120_000, maxBuffer: 8 * 1024 * 1024, encoding: 'utf8', env: { ...process.env, GIT_TERMINAL_PROMPT: '0' } },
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
export function refuseRepoName(name: string): string | null {
  if (name && name.length <= 100 && !/[\\/:]/.test(name) && !edgeSpace.test(name)) return null;
  return `폴더 이름 「${name}」은 zm-baton 서버가 저장소 이름으로 받지 않는다. 1~100자이고, 「/」·「\\」·「:」가 없고, 앞뒤에 공백이나 제어 문자가 없어야 한다. 폴더 이름을 바꾼 뒤 다시 고른다`;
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
export async function notAllFiles(dir: string, root: string | null, git: Run = run): Promise<string[]> {
  let scratch: string | null = null;
  try {
    let at: string[];
    if (root) {
      at = ['-C', root];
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

/** What prepare() made, to take back when the repository is not registered after all. */
export type Prepared = {
  root: string;
  /** What this call made, for the message: empty when the folder already had a commit. */
  made: string[];
  /** Takes back what this call made. Returns what it could not take back (empty when all went back). */
  undo: () => Promise<string[]>;
};

/**
 * Makes `f` a repository with a commit, as plan() said.
 *
 * Nothing is changed before the checks: who commits (Git's name and mail) and, for `files`, that the
 * folder has nothing notAllFiles() names. The commit is made with plumbing and set on the branch only if
 * the branch still has none, so a commit made meanwhile is kept and never followed by a second "first"
 * one. `empty` leaves the index alone: files someone staged stay staged and out of the commit.
 *
 * What it makes can be taken back (`undo`), and is, when a later step of this call fails:
 * 1. the branch it set is deleted only while it still holds this call's commit;
 * 2. a `.git` it made with `git init` is removed (only then: one that was there is never touched);
 * 3. otherwise the index `files` filled is put back as it was.
 */
export async function prepare(f: Folder, first: FirstCommit, git: Run = run): Promise<Prepared> {
  const nothing = async () => [] as string[];
  if (f.hasCommit && f.root) return { root: f.root, made: [], undo: nothing };
  const at = f.root ?? f.dir;
  for (const v of ['GIT_AUTHOR_IDENT', 'GIT_COMMITTER_IDENT']) {
    const who = await git('git', ['-C', at, 'var', v]);
    if (who.code !== 0) throw commitProblem(who);
  }
  if (first === 'files') {
    const problems = await notAllFiles(f.dir, f.root, git);
    if (problems.length) throw new Error(`파일을 모두 넣지 않았다. ${problems.join(' ')}. 빈 첫 커밋을 고르거나 직접 커밋한다`);
  }
  if (!f.root && existsSync(join(f.dir, '.git'))) {
    // Git does not read it as a repository; `git init` would build on it and taking back could not tell.
    throw new Error(`이 폴더에 Git이 저장소로 읽지 못하는 .git이 있다(${join(f.dir, '.git')}). 그것을 확인한 뒤 다시 고른다`);
  }
  let root = f.root;
  let inited = false;
  let index: { path: string; saved: Buffer | null } | null = null;
  let set: { name: string; commit: string } | null = null;
  const made: string[] = [];
  const undo = async (): Promise<string[]> => {
    if (!root) return [];
    const gitDir = join(root, '.git');
    if (set) {
      const del = await git('git', ['-C', root, 'update-ref', '-d', set.name, set.commit]);
      if (del.code !== 0) {
        return [`첫 커밋(${set.name}): 그사이 브랜치가 바뀌어 그대로 두었다`, ...(inited ? [`Git 저장소(${gitDir})`] : [])];
      }
    }
    if (inited) {
      try {
        rmSync(gitDir, { recursive: true, force: true });
        return [];
      } catch (err) {
        return [`Git 저장소(${gitDir}): ${(err as Error).message}`];
      }
    }
    if (index) {
      try {
        if (index.saved) writeFileSync(index.path, index.saved);
        else rmSync(index.path, { force: true });
      } catch (err) {
        return [`스테이징(${index.path}): ${(err as Error).message}`];
      }
    }
    return [];
  };
  try {
    if (!root) {
      root = resolve(f.dir);
      inited = true; // set before: a `git init` that fails half way is taken back too
      const init = await git('git', ['-C', f.dir, 'init', '-b', 'main']);
      if (init.code !== 0) throw new Error(`Git 저장소로 만들지 못했다: ${said(init)}`);
      made.push('Git 저장소(git init)');
    }
    const head = await git('git', ['-C', root, 'rev-parse', '--verify', '--quiet', 'HEAD']);
    if (head.code === 0) return { root, made: [], undo: nothing }; // someone committed meanwhile: that commit will do
    let tree: Ran;
    if (first === 'files') {
      const where = await git('git', ['-C', root, 'rev-parse', '--git-path', 'index']);
      if (where.code !== 0) throw new Error(`Git의 스테이징 파일을 찾지 못했다: ${said(where)}`);
      const path = resolve(root, printed(where.stdout));
      index = { path, saved: existsSync(path) ? readFileSync(path) : null };
      const add = await git('git', ['-C', root, 'add', '-A']);
      if (add.code !== 0) throw new Error(`파일을 커밋에 넣지 못했다: ${said(add)}`);
      made.push('스테이징(git add -A)');
      tree = await git('git', ['-C', root, 'write-tree']);
    } else {
      tree = await git('git', ['-C', root, 'mktree'], { input: '' });
    }
    if (tree.code !== 0) throw commitProblem(tree);
    const commit = await git('git', ['-C', root, 'commit-tree', tree.stdout.trim(), '-m', message(root)]);
    if (commit.code !== 0) throw commitProblem(commit);
    const ref = await git('git', ['-C', root, 'symbolic-ref', '-q', 'HEAD']);
    const name = ref.code === 0 && printed(ref.stdout) ? printed(ref.stdout) : 'refs/heads/main';
    // The old value "" makes this fail if the branch got a commit meanwhile instead of replacing it.
    const set1 = await git('git', ['-C', root, 'update-ref', name, commit.stdout.trim(), '']);
    if (set1.code !== 0) throw new Error(`첫 커밋을 브랜치에 걸지 못했다: ${said(set1)}`);
    set = { name, commit: commit.stdout.trim() };
    made.push('첫 커밋');
    return { root, made, undo };
  } catch (err) {
    throw new Error(`${(err as Error).message}${takenBack(made, await undo())}`);
  }
}

/** The sentence after a failure: what went back, or what did not. */
function takenBack(made: string[], left: string[]): string {
  if (left.length) return `\n\n앱이 이번에 만든 것 중 되돌리지 못한 것: ${left.join(', ')}`;
  if (made.length) return `\n\n앱이 이번에 만든 것(${made.join(', ')})은 되돌렸다. 폴더는 고르기 전과 같다.`;
  return '';
}

/**
 * prepare() then register(). When registering fails (the command, the server, the disk), what prepare
 * made is taken back, so a refusal anywhere later leaves the folder as it was picked.
 */
export async function addProject(
  f: Folder,
  first: FirstCommit,
  cli: string,
  git: Run = run,
  exec: Run = run,
): Promise<{ root: string; said: string }> {
  const p = await prepare(f, first, git);
  try {
    return { root: p.root, said: await register(cli, p.root, exec) };
  } catch (err) {
    throw new Error(`${(err as Error).message}${takenBack(p.made, await p.undo())}`);
  }
}

/** `zm-baton repo add <root>`; what it printed, or its own error. */
export async function register(cli: string, root: string, exec: Run = run): Promise<string> {
  const r = await exec(cli, ['repo', 'add', root]);
  if (r.code !== 0) throw new Error(`저장소를 등록하지 못했다: ${said(r)}`);
  return r.stdout.trim();
}
