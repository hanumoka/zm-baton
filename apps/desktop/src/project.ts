// 「프로젝트 폴더 더하기…」 apart from Electron, so a test can run it with Node alone (zm-docs DEC-0281):
// make a folder a Git repository with a first commit if it is not one yet, then register it with the
// zm-baton command (`zm-baton repo add`), the same way a person does in a terminal. The app never
// writes the repository list or calls the server for this itself.
import { execFile } from 'node:child_process';
import { existsSync, readdirSync, realpathSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { basename, isAbsolute, join, parse, relative, resolve, sep } from 'node:path';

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
    // Nothing waits on a person typing: stdin gets the input, if any, and ends.
    child.stdin?.end(opts.input ?? '');
  });

/** The zm-baton command: ZM_BATON_CLI, else the first on PATH, else where the install guide puts it. */
export function findCli(env: NodeJS.ProcessEnv = process.env, exists: (p: string) => boolean = existsSync, platform = process.platform): string | null {
  const exe = platform === 'win32' ? 'zm-baton.exe' : 'zm-baton';
  if (env.ZM_BATON_CLI) return exists(env.ZM_BATON_CLI) ? env.ZM_BATON_CLI : null;
  for (const d of (env.PATH ?? env.Path ?? '').split(platform === 'win32' ? ';' : ':')) {
    if (d.trim() && exists(join(d.trim(), exe))) return join(d.trim(), exe);
  }
  if (platform === 'win32' && env.LOCALAPPDATA) {
    const p = join(env.LOCALAPPDATA, 'zm-baton', 'bin', exe);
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

function within(p: string, root: string): boolean {
  const rel = relative(root.toLowerCase(), p.toLowerCase());
  return rel === '' || (!rel.startsWith('..') && !isAbsolute(rel));
}

/**
 * Why a folder must not become a project, or null. A home folder or a drive's top folder would put
 * everything under it in one repository; the zm-baton command refuses temp folders, so they are refused
 * here before anything is made in them.
 */
export function refuseFolder(dir: string, opts: { home?: string; temps?: string[] } = {}): string | null {
  const p = real(dir);
  const top = parse(p).root.toLowerCase();
  if (top === p.toLowerCase() || top === `${p.toLowerCase()}${sep}`) {
    return `드라이브 맨 위 폴더(${p})는 프로젝트 폴더로 쓰지 않는다. 그 안에 프로젝트 폴더를 만들어 고른다`;
  }
  const home = real(opts.home ?? homedir());
  if (p.toLowerCase() === home.toLowerCase()) {
    return `사용자 폴더(${p})는 프로젝트 폴더로 쓰지 않는다. 그 안에 프로젝트 폴더를 만들어 고른다`;
  }
  const temps = opts.temps ?? [tmpdir(), process.env.TMP, process.env.TEMP].filter((t): t is string => !!t);
  for (const t of temps) {
    if (within(p, real(t))) return `임시 폴더(${real(t)}) 안은 zm-baton이 저장소로 받지 않는다. 다른 곳의 폴더를 고른다`;
  }
  return null;
}

/** A folder as found: the repository it is in (null if none), whether that has a commit, and how many entries are waiting. */
export type Folder = { dir: string; root: string | null; hasCommit: boolean; entries: number };

const lines = (s: string) => s.split(/\r?\n/).filter((l) => l.trim() !== '');

/** Git's own words for a failure, short enough for a note. */
function said(r: Ran): string {
  const t = (r.stderr || r.stdout).trim();
  return t.length > 600 ? `${t.slice(0, 600)}…` : t;
}

export async function inspectFolder(dir: string, git: Run = run): Promise<Folder> {
  const top = await git('git', ['-C', dir, 'rev-parse', '--show-toplevel']);
  if (top.code !== 0) {
    if (!/not a git repository/i.test(top.stderr)) throw new Error(`Git이 이 폴더를 읽지 못했다: ${said(top)}`);
    return { dir, root: null, hasCommit: false, entries: readdirSync(dir).length };
  }
  const root = resolve(top.stdout.trim());
  const head = await git('git', ['-C', root, 'rev-parse', '--verify', '--quiet', 'HEAD']);
  if (head.code === 0) return { dir, root, hasCommit: true, entries: 0 };
  const status = await git('git', ['-C', root, 'status', '--porcelain', '--untracked-files=normal']);
  if (status.code !== 0) throw new Error(`Git이 이 저장소의 상태를 읽지 못했다: ${said(status)}`);
  return { dir, root, hasCommit: false, entries: lines(status.stdout).length };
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

/**
 * An empty first commit that leaves the index alone: files someone staged stay staged and out of the
 * commit. Made with the plumbing commands so it never takes the index.
 */
async function emptyCommit(root: string, git: Run) {
  const tree = await git('git', ['-C', root, 'mktree'], { input: '' });
  if (tree.code !== 0) throw commitProblem(tree);
  const commit = await git('git', ['-C', root, 'commit-tree', tree.stdout.trim(), '-m', message(root)]);
  if (commit.code !== 0) throw commitProblem(commit);
  const ref = await git('git', ['-C', root, 'symbolic-ref', '-q', 'HEAD']);
  const name = ref.code === 0 && ref.stdout.trim() ? ref.stdout.trim() : 'refs/heads/main';
  // The old value "" makes this fail if the branch got a commit meanwhile instead of replacing it.
  const set = await git('git', ['-C', root, 'update-ref', name, commit.stdout.trim(), '']);
  if (set.code !== 0) throw new Error(`첫 커밋을 브랜치에 걸지 못했다: ${said(set)}`);
}

/** Makes `f` a repository with a commit, as plan() said. Returns the repository's top folder. */
export async function prepare(f: Folder, first: FirstCommit, git: Run = run): Promise<string> {
  let root = f.root;
  if (!root) {
    const init = await git('git', ['-C', f.dir, 'init', '-b', 'main']);
    if (init.code !== 0) throw new Error(`Git 저장소로 만들지 못했다: ${said(init)}`);
    root = resolve(f.dir);
  }
  if (f.hasCommit) return root;
  const head = await git('git', ['-C', root, 'rev-parse', '--verify', '--quiet', 'HEAD']);
  if (head.code === 0) return root; // someone committed meanwhile: that commit will do
  if (first === 'files') {
    const add = await git('git', ['-C', root, 'add', '-A']);
    if (add.code !== 0) throw new Error(`파일을 커밋에 넣지 못했다: ${said(add)}`);
    const staged = await git('git', ['-C', root, 'diff', '--cached', '--quiet']);
    if (staged.code === 1) {
      const c = await git('git', ['-C', root, 'commit', '-q', '-m', message(root)]);
      if (c.code !== 0) throw commitProblem(c);
      return root;
    }
    if (staged.code !== 0) throw new Error(`커밋할 파일을 확인하지 못했다: ${said(staged)}`);
    // Everything was ignored: an empty first commit then.
  }
  await emptyCommit(root, git);
  return root;
}

/** `zm-baton repo add <root>`; what it printed, or its own error. */
export async function register(cli: string, root: string, exec: Run = run): Promise<string> {
  const r = await exec(cli, ['repo', 'add', root]);
  if (r.code !== 0) throw new Error(`저장소를 등록하지 못했다: ${said(r)}`);
  return r.stdout.trim();
}
