// 「프로젝트 폴더 더하기…」 without Electron (zm-docs DEC-0281): real Git in temporary folders, a fake zm-baton command.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, parse, sep, win32 } from 'node:path';
import { after, before, describe, test } from 'node:test';
import { addProject, findCli, inheritedGitEnv, inspectFolder, notAllFiles, plan, prepare, refuseFolder, refuseRepoName, register, repoName, run, tempDirs, within } from '../dist/project.js';

const base = mkdtempSync(join(tmpdir(), 'zmb-project-'));
const saved = {};
before(() => {
  // A Git of its own: no global settings of this PC, a fixed person for commits.
  const empty = join(base, 'gitconfig');
  writeFileSync(empty, '');
  for (const [k, v] of Object.entries({
    GIT_CONFIG_GLOBAL: empty,
    GIT_CONFIG_NOSYSTEM: '1',
    GIT_AUTHOR_NAME: 'Tester',
    GIT_AUTHOR_EMAIL: 'tester@example.invalid',
    GIT_COMMITTER_NAME: 'Tester',
    GIT_COMMITTER_EMAIL: 'tester@example.invalid',
  })) {
    saved[k] = process.env[k];
    process.env[k] = v;
  }
});
after(() => {
  for (const [k, v] of Object.entries(saved)) {
    if (v === undefined) delete process.env[k];
    else process.env[k] = v;
  }
  rmSync(base, { recursive: true, force: true });
});

let n = 0;
const folder = (files = {}) => {
  const d = join(base, `p${++n}`);
  mkdirSync(d, { recursive: true });
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(join(d, name, '..'), { recursive: true });
    writeFileSync(join(d, name), text);
  }
  return d;
};
const git = (d, ...args) => execFileSync('git', ['-C', d, ...args], { encoding: 'utf8' }).trim();

describe('run', () => {
  test('a program that ends without reading its input is no failure of run (EPIPE): its exit code says', async () => {
    const r = await run(process.execPath, ['-e', 'process.exit(3)'], { input: 'x'.repeat(8 * 1024 * 1024) });
    assert.equal(r.code, 3);
  });
  test('Git variables that point at another repository or index are not passed on; the caller\'s own are', async () => {
    const keep = { GIT_DIR: process.env.GIT_DIR, GIT_INDEX_FILE: process.env.GIT_INDEX_FILE };
    process.env.GIT_DIR = 'elsewhere';
    process.env.GIT_INDEX_FILE = 'elsewhere-index';
    try {
      const show = 'process.stdout.write(JSON.stringify([process.env.GIT_DIR ?? null, process.env.GIT_INDEX_FILE ?? null, process.env.GIT_CONFIG_GLOBAL ?? null]))';
      assert.deepEqual(JSON.parse((await run(process.execPath, ['-e', show])).stdout), [null, null, process.env.GIT_CONFIG_GLOBAL]);
      assert.deepEqual(JSON.parse((await run(process.execPath, ['-e', show], { env: { GIT_INDEX_FILE: 'mine' } })).stdout), [null, 'mine', process.env.GIT_CONFIG_GLOBAL]);
    } finally {
      for (const [k, v] of Object.entries(keep)) {
        if (v === undefined) delete process.env[k];
        else process.env[k] = v;
      }
    }
  });
  test('inheritedGitEnv names them, in any letter case only on Windows', () => {
    assert.deepEqual(inheritedGitEnv({ GIT_INDEX_FILE: 'x', GIT_DIR: 'y', GIT_CONFIG_GLOBAL: 'z', PATH: 'p' }, 'linux'), ['GIT_DIR', 'GIT_INDEX_FILE']);
    assert.deepEqual(inheritedGitEnv({ git_index_file: 'x' }, 'win32'), ['git_index_file']);
    assert.deepEqual(inheritedGitEnv({ git_index_file: 'x' }, 'linux'), []);
  });
});

describe('findCli', () => {
  const has = (...paths) => (p) => paths.includes(p);
  test('ZM_BATON_CLI wins, but only if it exists', () => {
    assert.equal(findCli({ ZM_BATON_CLI: 'C:\\x\\zm-baton.exe', PATH: 'C:\\y' }, has('C:\\x\\zm-baton.exe', 'C:\\y\\zm-baton.exe'), 'win32'), 'C:\\x\\zm-baton.exe');
    assert.equal(findCli({ ZM_BATON_CLI: 'C:\\x\\zm-baton.exe' }, has(), 'win32'), null);
  });
  test('the first on PATH, then the install folder', () => {
    // Windows paths on any PC the tests run on (CI runs Ubuntu).
    assert.equal(findCli({ PATH: 'C:\\a;C:\\b' }, has('C:\\b\\zm-baton.exe'), 'win32'), 'C:\\b\\zm-baton.exe');
    assert.equal(findCli({ PATH: 'C:\\a', LOCALAPPDATA: 'C:\\L' }, has('C:\\L\\zm-baton\\bin\\zm-baton.exe'), 'win32'), 'C:\\L\\zm-baton\\bin\\zm-baton.exe');
    assert.equal(findCli({ PATH: 'C:\\a', LOCALAPPDATA: 'C:\\L' }, has(), 'win32'), null);
    assert.equal(findCli({ PATH: '/usr/bin:/opt/zm/bin' }, has('/opt/zm/bin/zm-baton'), 'linux'), '/opt/zm/bin/zm-baton');
    assert.equal(win32.join('C:\\b', 'zm-baton.exe'), 'C:\\b\\zm-baton.exe');
  });
});

describe('refuseFolder', () => {
  const work = folder();
  test('a folder name that starts or ends in a space is refused, on any level', () => {
    // Windows itself drops a trailing ASCII space from a new folder's name, so that one only elsewhere.
    for (const name of process.platform === 'win32' ? ['demo\u00a0', ' demo'] : ['demo\u00a0', 'demo ', ' demo']) {
      const d = join(work, name);
      mkdirSync(d, { recursive: true });
      assert.match(refuseFolder(d, { home: join(base, 'nobody'), temps: [] }), /앞이나 뒤에 공백/, JSON.stringify(name));
      const inner = join(d, 'game');
      mkdirSync(inner, { recursive: true });
      assert.match(refuseFolder(inner, { home: join(base, 'nobody'), temps: [] }), /앞이나 뒤에 공백/, JSON.stringify(name));
    }
    assert.equal(refuseFolder(join(work, 'my game'), { home: join(base, 'nobody'), temps: [] }), null);
  });
  test('on Linux and macOS a backslash is part of a folder name, not a separator', (t) => {
    if (sep !== '/') return t.skip('Windows separates with a backslash');
    const d = join(work, ['alpha', ' beta'].join(String.fromCharCode(92)));
    mkdirSync(d, { recursive: true });
    assert.equal(refuseFolder(d, { home: join(base, 'nobody'), temps: [] }), null);
  });
  test('a home folder, a drive top and a temp folder are refused', () => {
    assert.match(refuseFolder(work, { home: work, temps: [] }), /사용자 폴더/);
    assert.match(refuseFolder(parse(work).root, { home: work, temps: [] }), /드라이브 맨 위/);
    assert.match(refuseFolder(work, { home: join(base, 'nobody'), temps: [base] }), /임시 폴더/);
  });
  test('a folder of its own is fine', () => {
    assert.equal(refuseFolder(work, { home: join(base, 'nobody'), temps: [join(base, 'elsewhere')] }), null);
  });
  test('inside is judged by whole path parts', () => {
    assert.equal(within(join(base, 'p', '..project'), join(base, 'p')), true);
    assert.equal(within(join(base, '..p'), base), true);
    assert.equal(within(join(base, 'p'), join(base, 'p')), true);
    assert.equal(within(base, join(base, 'p')), false);
    assert.equal(within(join(base, 'p2'), join(base, 'p')), false);
  });
  test('the temp folders are the ones the zm-baton command refuses, TMPDIR too', () => {
    const t = tempDirs({ TMP: 'x1', TEMP: 'x2', TMPDIR: 'x3' });
    for (const x of ['x1', 'x2', 'x3']) assert.ok(t.includes(x), x);
  });
});

describe('refuseRepoName', () => {
  test('the server takes a folder name of 1-100 characters without a slash, a backslash or a colon', () => {
    const c = String.fromCharCode;
    for (const ok of ['demo', '두근두근 게임', 'x'.repeat(100), 'a b', `a${c(0x85)}b`]) assert.equal(refuseRepoName(ok), null, ok);
    // U+001C is space to Kotlin only, U+0085 to Go only, U+FEFF to JavaScript only: all refused at an end.
    const ends = [c(0x1c), `a${c(0x1c)}`, c(0x85), `demo${c(0x85)}`, `${c(0xfeff)}demo`, `demo${c(0x3000)}`, `demo${c(0xa0)}`];
    for (const bad of ['', '   ', 'x'.repeat(101), 'a:b', 'a/b', ['alpha', ' beta'].join(c(92)), ...ends]) {
      assert.match(refuseRepoName(bad), /저장소 이름으로 받지 않는다/, JSON.stringify(bad));
    }
  });
});

describe('refuseRepoName and the worktree folder beside', () => {
  test('on Linux the worktree folder beside must fit in 255 bytes; macOS and Windows count characters', () => {
    const long = '가'.repeat(81); // 243 bytes, 257 with -zm-baton-runs
    assert.match(refuseRepoName(long, 'linux'), /작업 트리 폴더/);
    assert.equal(refuseRepoName(long, 'darwin'), null);
    assert.equal(refuseRepoName(long, 'win32'), null);
    assert.equal(refuseRepoName('가'.repeat(80), 'linux'), null);
  });
});

describe('repoName', () => {
  test('a folder reached through a junction or link is named as its real folder', async () => {
    const parent = folder();
    const target = join(parent, 'x'.repeat(101));
    const link = join(parent, 'demo');
    mkdirSync(target);
    symlinkSync(target, link, process.platform === 'win32' ? 'junction' : 'dir');
    const f = await inspectFolder(link);
    assert.equal(f.root, null);
    assert.equal(repoName(f), 'x'.repeat(101));
    assert.match(refuseRepoName(repoName(f)), /저장소 이름으로 받지 않는다/);
    git(target, 'init', '-q', '-b', 'main');
    assert.equal(repoName(await inspectFolder(link)), 'x'.repeat(101));
  });
});

describe('inspectFolder', () => {
  test('a repository whose name ends in a space is that one, not the sibling without it', async () => {
    const parent = folder();
    const sibling = join(parent, 'demo');
    const chosen = join(parent, 'demo\u00a0');
    for (const d of [sibling, chosen]) {
      mkdirSync(d);
      git(d, 'init', '-q', '-b', 'main');
    }
    git(sibling, 'commit', '-q', '--allow-empty', '-m', 'one');
    const f = await inspectFolder(chosen);
    assert.equal(f.root, chosen);
    assert.equal(f.hasCommit, false);
    assert.equal(await prepare(f, 'empty'), chosen);
    assert.equal(git(chosen, 'rev-list', '--count', 'HEAD'), '1');
    assert.equal(git(sibling, 'rev-list', '--count', 'HEAD'), '1');
    const seen = [];
    await register('zm-baton', chosen, async (_file, args) => (seen.push(args), { code: 0, stdout: '', stderr: '' }));
    assert.deepEqual(seen, [['repo', 'add', '--top', chosen]]);
  });
  test('a folder that is no repository: its entries are counted', async () => {
    const d = folder({ 'a.txt': 'a', 'src/b.js': 'b' });
    assert.deepEqual(await inspectFolder(d), { dir: d, root: null, hasCommit: false, entries: 2, notAllFiles: [] });
  });
  test('a repository with no commit counts what waits, staged or not', async () => {
    const d = folder({ 'a.txt': 'a', 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    git(d, 'add', 'a.txt');
    const f = await inspectFolder(d);
    assert.equal(f.hasCommit, false);
    assert.equal(f.entries, 2);
  });
  test('a folder inside a repository names the repository', async () => {
    const d = folder({ 'sub/x.txt': 'x' });
    git(d, 'init', '-q', '-b', 'main');
    git(d, 'commit', '-q', '--allow-empty', '-m', 'one');
    const f = await inspectFolder(join(d, 'sub'));
    assert.equal(f.root?.toLowerCase(), d.toLowerCase());
    assert.equal(f.hasCommit, true);
  });
  test('a folder with a Git repository inside is said before 「파일을 모두 넣어」 is offered', async () => {
    const d = folder({ 'index.html': 'x', '.gitignore': 'ignored/\n' });
    mkdirSync(join(d, 'lib', 'inner'), { recursive: true });
    git(join(d, 'lib', 'inner'), 'init', '-q', '-b', 'main');
    mkdirSync(join(d, 'ignored', 'repo'), { recursive: true });
    git(join(d, 'ignored', 'repo'), 'init', '-q', '-b', 'main');
    const f = await inspectFolder(d);
    assert.equal(f.root, null);
    assert.equal(f.notAllFiles.length, 1);
    assert.match(f.notAllFiles[0], /lib\/inner\//);
    assert.doesNotMatch(f.notAllFiles[0], /ignored/);
    // Looked at without making anything in the folder.
    assert.throws(() => git(d, 'rev-parse', '--git-dir'));
  });
  test('a staged file .gitignore now names is said too', async () => {
    const d = folder({ 'a.txt': 'a', 'secret.txt': 's' });
    git(d, 'init', '-q', '-b', 'main');
    git(d, 'add', 'secret.txt');
    writeFileSync(join(d, '.gitignore'), 'secret.txt\n');
    const f = await inspectFolder(d);
    assert.equal(f.notAllFiles.length, 1);
    assert.match(f.notAllFiles[0], /secret\.txt/);
  });
  test('a Git repository staged already is said too, and the empty first commit keeps it staged', async () => {
    const d = folder({ 'a.txt': 'a' });
    git(d, 'init', '-q', '-b', 'main');
    mkdirSync(join(d, 'inner'));
    git(join(d, 'inner'), 'init', '-q', '-b', 'main');
    git(join(d, 'inner'), 'commit', '-q', '--allow-empty', '-m', 'inner');
    execFileSync('git', ['-C', d, 'add', 'inner'], { stdio: 'ignore' });
    assert.equal(git(d, 'status', '--porcelain'), 'A  inner\n?? a.txt');
    const f = await inspectFolder(d);
    assert.equal(f.notAllFiles.length, 1);
    assert.match(f.notAllFiles[0], /inner\//);
    await assert.rejects(prepare(f, 'files'), /파일을 모두 넣지 않았다/);
    await prepare(f, 'empty');
    assert.equal(git(d, 'ls-tree', '-r', 'HEAD'), '');
    assert.equal(git(d, 'status', '--porcelain'), 'A  inner\n?? a.txt');
  });
  test('a staged repository whose name holds a line break is still said', async () => {
    const fake = async (_file, args) => ({
      code: 0,
      stderr: '',
      stdout: args.includes('--stage') ? ['100644 e69de29 0\ta.txt', '160000 abc1234 0\tin\nner', ''].join('\x00') : '',
    });
    const problems = await notAllFiles('/p', '/p', fake);
    assert.equal(problems.length, 1);
    assert.ok(problems[0].includes('in\nner/'), problems[0]);
  });
  test('a plain folder has nothing to say', async () => {
    const d = folder({ 'a.txt': 'a', 'src/b.js': 'b' });
    assert.deepEqual((await inspectFolder(d)).notAllFiles, []);
    assert.deepEqual(await notAllFiles(d, null), []);
  });
  test('a Git failure other than "no repository" is said, not taken for an empty folder', async () => {
    const fake = async () => ({ code: 128, stdout: '', stderr: 'fatal: detected dubious ownership in repository' });
    await assert.rejects(inspectFolder('C:\\nowhere', fake), /Git이 이 폴더를 읽지 못했다: fatal: detected dubious ownership/);
  });
});

describe('prepare', () => {
  test('an empty folder becomes a repository on main with an empty first commit', async () => {
    const d = folder();
    const root = await prepare(await inspectFolder(d), 'empty');
    assert.equal(root.toLowerCase(), d.toLowerCase());
    assert.equal(git(d, 'branch', '--show-current'), 'main');
    assert.equal(git(d, 'ls-tree', '-r', 'HEAD'), '');
    assert.match(git(d, 'log', '--format=%s'), /^chore: start p\d+ with zm-baton$/);
  });
  test('「파일을 모두 넣어」 commits what .gitignore lets in', async () => {
    const d = folder({ 'index.html': '<p>hi</p>', '.gitignore': 'secret.txt\n', 'secret.txt': 'x' });
    await prepare(await inspectFolder(d), 'files');
    assert.deepEqual(git(d, 'ls-tree', '-r', '--name-only', 'HEAD').split('\n').sort(), ['.gitignore', 'index.html']);
    assert.equal(git(d, 'status', '--porcelain'), '');
  });
  test('「빈 첫 커밋」 leaves the files and what was staged where they were', async () => {
    const d = folder({ 'a.txt': 'a', 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    git(d, 'add', 'a.txt');
    await prepare(await inspectFolder(d), 'empty');
    assert.equal(git(d, 'ls-tree', '-r', 'HEAD'), '');
    assert.equal(git(d, 'status', '--porcelain'), 'A  a.txt\n?? b.txt');
  });
  test('when everything is ignored, 「파일을 모두 넣어」 still leaves a first commit', async () => {
    const d = folder({ '.gitignore': '*\n' });
    await prepare(await inspectFolder(d), 'files');
    assert.equal(git(d, 'rev-list', '--count', 'HEAD'), '1');
  });
  test('a repository someone else began on another branch name keeps that name', async () => {
    const d = folder();
    git(d, 'init', '-q', '-b', 'trunk');
    await prepare(await inspectFolder(d), 'empty');
    assert.equal(git(d, 'branch', '--show-current'), 'trunk');
  });
  test('a repository that already has a commit is left as it is', async () => {
    const d = folder({ 'a.txt': 'a' });
    git(d, 'init', '-q', '-b', 'main');
    git(d, 'commit', '-q', '--allow-empty', '-m', 'mine');
    await prepare(await inspectFolder(d), 'files');
    assert.equal(git(d, 'log', '--format=%s'), 'mine');
    assert.equal(git(d, 'status', '--porcelain'), '?? a.txt');
  });
  test('a commit made meanwhile is kept instead of a second first commit', async () => {
    const d = folder();
    git(d, 'init', '-q', '-b', 'main');
    const f = await inspectFolder(d);
    git(d, 'commit', '-q', '--allow-empty', '-m', 'meanwhile');
    await prepare(f, 'empty');
    assert.equal(git(d, 'log', '--format=%s'), 'meanwhile');
  });
  test('「파일을 모두 넣어」 refuses, changing nothing, when the folder got a repository inside meanwhile', async () => {
    const d = folder({ 'index.html': 'x' });
    const f = await inspectFolder(d);
    mkdirSync(join(d, 'inner'));
    git(join(d, 'inner'), 'init', '-q', '-b', 'main');
    await assert.rejects(prepare(f, 'files'), /파일을 모두 넣지 않았다.*inner/);
    assert.throws(() => git(d, 'rev-parse', '--verify', '-q', 'HEAD'));
    assert.equal(git(join(d, 'inner'), 'rev-parse', '--show-toplevel').toLowerCase().endsWith('inner'), true);
  });
  test('「파일을 모두 넣어」 keeps a commit made meanwhile instead of making a second first commit', async () => {
    const d = folder({ 'a.txt': 'a' });
    git(d, 'init', '-q', '-b', 'main');
    const f = await inspectFolder(d);
    git(d, 'commit', '-q', '--allow-empty', '-m', 'meanwhile');
    await prepare(f, 'files');
    assert.equal(git(d, 'log', '--format=%s'), 'meanwhile');
    assert.equal(git(d, 'status', '--porcelain'), '?? a.txt');
  });
  test('no name for commits: says what to set, with no commit made', async () => {
    const d = folder();
    git(d, 'init', '-q', '-b', 'main');
    git(d, 'config', 'user.useConfigOnly', 'true');
    const keep = {};
    for (const k of ['GIT_AUTHOR_NAME', 'GIT_AUTHOR_EMAIL', 'GIT_COMMITTER_NAME', 'GIT_COMMITTER_EMAIL']) {
      keep[k] = process.env[k];
      delete process.env[k];
    }
    try {
      await assert.rejects(prepare(await inspectFolder(d), 'empty'), /이름과 메일이 없어/);
    } finally {
      Object.assign(process.env, keep);
    }
    assert.throws(() => git(d, 'rev-parse', '--verify', '-q', 'HEAD'));
  });
  test('no name for commits, a folder that is no repository: nothing is made in it', async () => {
    const d = folder({ 'a.txt': 'a' });
    const keep = {};
    for (const k of ['GIT_AUTHOR_NAME', 'GIT_AUTHOR_EMAIL', 'GIT_COMMITTER_NAME', 'GIT_COMMITTER_EMAIL', 'GIT_CONFIG_GLOBAL']) keep[k] = process.env[k];
    const strict = join(base, `strict${++n}`);
    writeFileSync(strict, '[user]\n\tuseConfigOnly = true\n');
    process.env.GIT_CONFIG_GLOBAL = strict;
    for (const k of ['GIT_AUTHOR_NAME', 'GIT_AUTHOR_EMAIL', 'GIT_COMMITTER_NAME', 'GIT_COMMITTER_EMAIL']) delete process.env[k];
    try {
      await assert.rejects(prepare(await inspectFolder(d), 'files'), /이름과 메일이 없어/);
    } finally {
      Object.assign(process.env, keep);
    }
    assert.throws(() => git(d, 'rev-parse', '--git-dir'));
  });
});

describe('addProject', () => {
  const refused = async () => ({ code: 1, stdout: '', stderr: 'the server refused' });
  const ok = async (_f, args) => ({ code: 0, stdout: `added ${args.at(-1)}`, stderr: '' });
  test('a refused registration leaves what was made and says so; adding again only registers', async () => {
    const d = folder({ 'index.html': '<p>hi</p>' });
    await assert.rejects(addProject(await inspectFolder(d), 'files', 'zm-baton', run, refused), (err) => {
      assert.match(err.message, /저장소를 등록하지 못했다: the server refused/);
      assert.match(err.message, /Git 저장소와 커밋은 그대로 있다/);
      return true;
    });
    const first = git(d, 'rev-parse', 'HEAD');
    const again = await inspectFolder(d);
    assert.equal(again.hasCommit, true);
    const r = await addProject(again, 'empty', 'zm-baton', run, ok);
    assert.equal(r.said, `added ${r.root}`);
    assert.equal(git(d, 'rev-parse', 'HEAD'), first);
  });
  test('what the person does meanwhile is never touched by a refused registration', async () => {
    const d = folder({ 'a.txt': 'a' });
    const late = async () => {
      git(d, 'switch', '-q', '-c', 'mine');
      git(d, 'commit', '-q', '--allow-empty', '-m', 'mine');
      writeFileSync(join(d, 'a.txt'), 'staged while waiting');
      git(d, 'add', 'a.txt');
      return refused();
    };
    await assert.rejects(addProject(await inspectFolder(d), 'files', 'zm-baton', run, late), /그대로 있다/);
    assert.equal(git(d, 'rev-list', '--count', 'mine'), '2');
    assert.equal(git(d, 'show', ':a.txt'), 'staged while waiting');
  });
  test('the message after a refused registration claims nothing as the app\'s', async () => {
    // the app made the repository, the person the first commit
    const d = folder({ 'a.txt': 'a' });
    let once = true;
    const meanwhile = async (file, args, opts) => {
      if (once && args.includes('--verify')) {
        once = false;
        git(d, 'commit', '-q', '--allow-empty', '-m', 'mine');
      }
      return run(file, args, opts);
    };
    await assert.rejects(addProject(await inspectFolder(d), 'empty', 'zm-baton', meanwhile, refused), (err) => {
      assert.match(err.message, /이 폴더의 Git 저장소와 커밋은 그대로 있다/);
      assert.doesNotMatch(err.message, /앱이 (이번에 )?만든/);
      return true;
    });
    assert.equal(git(d, 'log', '--format=%s'), 'mine');
  });
  test('a repository the person makes while the app asks stops everything, with nothing changed', async () => {
    // they make it and commit: the app does not take it for its own
    const d = folder({ 'a.txt': 'a' });
    const f = await inspectFolder(d);
    git(d, 'init', '-q', '-b', 'mine');
    git(d, 'commit', '-q', '--allow-empty', '-m', 'mine');
    await assert.rejects(addProject(f, 'empty', 'zm-baton', run, refused), /Git 저장소가 바뀌었다.*다시 고른다/s);
    assert.equal(git(d, 'log', '--format=%s'), 'mine');
    // they make it, stage a file and then ignore it: 「파일을 모두 넣어」 commits nothing of it
    const e = folder({ 'local.txt': 'l', 'b.txt': 'b' });
    const g = await inspectFolder(e);
    git(e, 'init', '-q', '-b', 'main');
    git(e, 'add', 'local.txt');
    writeFileSync(join(e, '.gitignore'), 'local.txt');
    await assert.rejects(addProject(g, 'files', 'zm-baton', run, refused), /Git 저장소가 바뀌었다/);
    assert.throws(() => git(e, 'rev-parse', '--verify', '-q', 'HEAD'));
    assert.equal(git(e, 'diff', '--cached', '--name-only'), 'local.txt');
  });
  test('a repository that appears in the last moment is not taken for the app\'s', async () => {
    const d = folder({ 'a.txt': 'a' });
    let once = true;
    const late = async (file, args, opts) => {
      if (once && args.includes('var')) {
        once = false; // after the folder was read again, before the app makes its repository
        git(d, 'init', '-q', '-b', 'mine');
      }
      return run(file, args, opts);
    };
    await assert.rejects(addProject(await inspectFolder(d), 'empty', 'zm-baton', late, refused), /Git 저장소가 바뀌었다/);
    assert.equal(git(d, 'symbolic-ref', 'HEAD'), 'refs/heads/mine');
    assert.throws(() => git(d, 'rev-parse', '--verify', '-q', 'HEAD'));
  });
  test('a .git moved away while the app works: the repository above is never reached, and nothing of the app\'s is left in it', async () => {
    for (const [first, at] of [['files', '--git-path'], ['empty', '--verify'], ['files', 'write-tree']]) {
      const where = `${first} at ${at}`;
      const parent = folder({ 'outside.txt': 'o', 'picked/local.txt': 'l' });
      git(parent, 'init', '-q', '-b', 'main');
      const picked = join(parent, 'picked');
      git(picked, 'init', '-q', '-b', 'main');
      const f = await inspectFolder(picked);
      const away = join(folder(), 'kept-away');
      let moved = null;
      const move = async (file, args, opts) => {
        if (moved === null && args.includes(at)) {
          try {
            renameSync(join(picked, '.git'), away);
            moved = true;
          } catch {
            moved = false; // Windows: a folder cannot move while a file in it is open (the app's lock)
          }
        }
        return run(file, args, opts);
      };
      const err = await addProject(f, first, 'zm-baton', move, refused).catch((e) => e);
      assert.ok(err instanceof Error, where);
      assert.notEqual(moved, null, `${where}: the move was never tried`);
      assert.throws(() => git(parent, 'rev-parse', '--verify', '-q', 'HEAD'), `${where}: the repository above got a commit`);
      assert.deepEqual(readdirSync(join(parent, '.git')).filter((n) => n.startsWith('index')), [], `${where}: the index above changed`);
      if (!moved) continue;
      renameSync(away, join(picked, '.git')); // the person puts it back
      git(picked, 'add', 'local.txt'); // fails while a lock of the app's is left
      assert.deepEqual(readdirSync(join(picked, '.git')).filter((n) => n.startsWith('zm-baton-') || n === 'index.lock'), [], where);
    }
  });
  test('a first commit the person makes while the app asks is registered as it is', async () => {
    const d = folder({ 'a.txt': 'a', 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    const f = await inspectFolder(d);
    git(d, 'add', 'a.txt');
    writeFileSync(join(d, '.gitignore'), 'a.txt');
    git(d, 'add', '.gitignore');
    git(d, 'commit', '-q', '-m', 'mine');
    const seen = [];
    const r = await addProject(f, 'files', 'zm-baton', run, async (file, args) => {
      seen.push(args);
      return ok(file, args);
    });
    assert.deepEqual(seen, [['repo', 'add', '--top', r.root]]);
    assert.equal(git(d, 'rev-list', '--count', 'HEAD'), '1');
    assert.equal(git(d, 'log', '--format=%s'), 'mine');
  });
  test('a repository that had a commit gets the plain error', async () => {
    const d = folder();
    git(d, 'init', '-q', '-b', 'main');
    git(d, 'commit', '-q', '--allow-empty', '-m', 'one');
    await assert.rejects(addProject(await inspectFolder(d), 'empty', 'zm-baton', run, refused), (err) => {
      assert.match(err.message, /the server refused/);
      assert.doesNotMatch(err.message, /그대로 있다/);
      return true;
    });
  });
});

describe('「파일을 모두 넣어」 under Git\'s index lock', () => {
  const refused = async () => ({ code: 1, stdout: '', stderr: 'the server refused' });
  // Runs `act` once, when the app's `git add -A` starts (the app runs it on its copy of the index).
  const during = (act) => {
    let once = true;
    return async (file, args, opts) => {
      if (once && args.includes('add')) {
        once = false;
        act();
      }
      return run(file, args, opts);
    };
  };
  const leftovers = (d) => readdirSync(join(d, '.git')).filter((n) => n.startsWith('index.'));
  test('staging by the person waits for the app; a file they ignore meanwhile stays out', async () => {
    const d = folder({ 'local.txt': 'l', 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    let stagedMeanwhile = true;
    const act = () => {
      try {
        git(d, 'add', 'local.txt');
      } catch {
        stagedMeanwhile = false; // Git refused: the app holds index.lock
      }
      writeFileSync(join(d, '.gitignore'), 'local.txt');
    };
    await assert.rejects(addProject(await inspectFolder(d), 'files', 'zm-baton', during(act), refused), /그대로 있다/);
    assert.equal(stagedMeanwhile, false);
    assert.equal(git(d, 'ls-tree', '-r', '--name-only', 'HEAD'), ['.gitignore', 'b.txt'].join(String.fromCharCode(10)));
    assert.equal(git(d, 'status', '--porcelain'), '');
    assert.deepEqual(leftovers(d), []);
  });
  test('a staged file ignored meanwhile stops the commit, and the staging stays as it was', async () => {
    const d = folder({ 'local.txt': 'l', 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    git(d, 'add', 'local.txt');
    const act = () => writeFileSync(join(d, '.gitignore'), 'local.txt');
    await assert.rejects(addProject(await inspectFolder(d), 'files', 'zm-baton', during(act), refused), /\.gitignore에 적힌 것이 있다\(local\.txt\)/);
    assert.throws(() => git(d, 'rev-parse', '--verify', '-q', 'HEAD'));
    assert.equal(git(d, 'diff', '--cached', '--name-only'), 'local.txt');
    assert.deepEqual(leftovers(d), []);
  });
  test('a repository that appears inside meanwhile stops the commit', async () => {
    const d = folder({ 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    const act = () => {
      mkdirSync(join(d, 'inner'));
      git(join(d, 'inner'), 'init', '-q', '-b', 'main');
      git(join(d, 'inner'), 'commit', '-q', '--allow-empty', '-m', 'inner');
    };
    await assert.rejects(addProject(await inspectFolder(d), 'files', 'zm-baton', during(act), refused), /안에 Git 저장소가 있다\(inner\/\)/);
    assert.throws(() => git(d, 'rev-parse', '--verify', '-q', 'HEAD'));
    assert.deepEqual(leftovers(d), []);
  });
  test('a file of the person\'s beside the index is never used or removed', async () => {
    const d = folder({ 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    writeFileSync(join(d, '.git', 'index.zm-baton'), 'mine');
    await assert.rejects(addProject(await inspectFolder(d), 'files', 'zm-baton', run, refused), /그대로 있다/);
    assert.equal(git(d, 'ls-tree', '-r', '--name-only', 'HEAD'), 'b.txt');
    assert.equal(readFileSync(join(d, '.git', 'index.zm-baton'), 'utf8'), 'mine');
  });
  test('when the index cannot be replaced after the commit: the lock goes and the message says how to recover', async () => {
    const d = folder({ 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    let once = true;
    const blocked = async (file, args, opts) => {
      if (once && args.includes('update-ref')) {
        once = false;
        mkdirSync(join(d, '.git', 'index')); // nothing can be renamed over a folder
      }
      return run(file, args, opts);
    };
    await assert.rejects(addProject(await inspectFolder(d), 'files', 'zm-baton', blocked, refused), /첫 커밋은 만들었지만 스테이징을 그 커밋에 맞추지 못했다.*git reset/s);
    assert.equal(git(d, 'ls-tree', '-r', '--name-only', 'HEAD'), 'b.txt');
    assert.deepEqual(leftovers(d), []); // no index.lock left to block Git
  });
  test('a .gitignore changed back before the check is judged by the rules the commit holds', async () => {
    const d = folder({ 'local.txt': 'l', 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    git(d, 'add', 'local.txt');
    let step = 0;
    const flip = async (file, args, opts) => {
      if (step === 0 && args.includes('add')) {
        step = 1;
        writeFileSync(join(d, '.gitignore'), 'local.txt'); // in before the app adds
      }
      const r = await run(file, args, opts);
      if (step === 1 && args.includes('write-tree')) {
        step = 2;
        writeFileSync(join(d, '.gitignore'), ''); // out again before the app checks
      }
      return r;
    };
    await assert.rejects(addProject(await inspectFolder(d), 'files', 'zm-baton', flip, refused), /\.gitignore에 적힌 것이 있다\(local\.txt\)/);
    assert.throws(() => git(d, 'rev-parse', '--verify', '-q', 'HEAD'));
    assert.equal(git(d, 'diff', '--cached', '--name-only'), 'local.txt');
    assert.deepEqual(leftovers(d), []);
  });
  test('an index the app\'s environment puts inside the project: files are not put in, that index is left alone', async () => {
    const d = folder({ 'a.txt': 'a', 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    const keep = process.env.GIT_INDEX_FILE;
    process.env.GIT_INDEX_FILE = join(d, 'staging');
    try {
      git(d, 'add', 'a.txt'); // the person's Git, with the variable, stages into that file
      const f = await inspectFolder(d);
      assert.match(f.notAllFiles.join(' '), /환경 변수\(GIT_INDEX_FILE\)를 물려받았다/);
      await assert.rejects(addProject(f, 'files', 'zm-baton', run, refused), /GIT_INDEX_FILE/);
      assert.throws(() => git(d, 'rev-parse', '--verify', '-q', 'HEAD'));
      assert.equal(git(d, 'diff', '--cached', '--name-only'), 'a.txt');
      // the empty first commit goes into the folder's own repository; that index stays as it was
      await assert.rejects(addProject(await inspectFolder(d), 'empty', 'zm-baton', run, refused), /그대로 있다/);
      assert.equal(git(d, 'ls-tree', '-r', '--name-only', 'HEAD'), '');
      assert.equal(git(d, 'diff', '--cached', '--name-only'), 'a.txt');
      assert.deepEqual(readdirSync(d).filter((n) => n.startsWith('staging')), ['staging']);
      assert.deepEqual(readdirSync(join(d, '.git')).filter((n) => n.startsWith('zm-baton-') || n.startsWith('index')), []);
    } finally {
      if (keep === undefined) delete process.env.GIT_INDEX_FILE;
      else process.env.GIT_INDEX_FILE = keep;
    }
  });
  test('a Git folder kept inside the project under another name: files are not put in, nothing is made', async () => {
    const d = folder({ 'a.txt': 'a', 'b.txt': 'b' });
    git(d, 'init', '-q', '--separate-git-dir', 'metadata', '-b', 'main');
    git(d, 'add', 'a.txt');
    const f = await inspectFolder(d);
    assert.match(f.notAllFiles.join(' '), /Git 관리 폴더\(metadata\)가 이 폴더 안에 다른 이름으로 있다/);
    await assert.rejects(addProject(f, 'files', 'zm-baton', run, refused), /Git 관리 폴더\(metadata\)/);
    assert.throws(() => git(d, 'rev-parse', '--verify', '-q', 'HEAD'));
    assert.equal(git(d, 'diff', '--cached', '--name-only'), 'a.txt');
    assert.deepEqual(readdirSync(join(d, 'metadata')).filter((n) => n.startsWith('zm-baton-') || n === 'index.lock'), []);
    // the empty first commit is what the app offers, and it holds nothing
    await assert.rejects(addProject(await inspectFolder(d), 'empty', 'zm-baton', run, refused), /그대로 있다/);
    assert.equal(git(d, 'ls-tree', '-r', '--name-only', 'HEAD'), '');
    // the usual place, .git at the top, is no problem
    const e = folder({ 'b.txt': 'b' });
    git(e, 'init', '-q', '-b', 'main');
    assert.deepEqual(await notAllFiles(e, (await inspectFolder(e)).root), []);
  });
  test('a rules file spelled in other letters is judged as Git reads it', async () => {
    const d = folder({ 'a.txt': 'a', 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    git(d, 'add', 'a.txt');
    const act = () => writeFileSync(join(d, '.GITIGNORE'), 'a.txt');
    const err = await addProject(await inspectFolder(d), 'files', 'zm-baton', during(act), refused).catch((e) => e);
    assert.ok(err instanceof Error);
    if (existsSync(join(d, '.gitignore'))) {
      // the folder ignores letter case, so Git reads .GITIGNORE as the rules file
      assert.match(err.message, /\.gitignore에 적힌 것이 있다\(a\.txt\)/);
      assert.throws(() => git(d, 'rev-parse', '--verify', '-q', 'HEAD'));
      assert.equal(git(d, 'diff', '--cached', '--name-only'), 'a.txt');
    } else {
      assert.match(err.message, /그대로 있다/);
      assert.equal(git(d, 'ls-tree', '-r', '--name-only', 'HEAD'), ['.GITIGNORE', 'a.txt', 'b.txt'].join(String.fromCharCode(10)));
    }
    assert.deepEqual(leftovers(d), []);
  });
  test('the temp folder is not used: missing, or inside the project, the commit holds only the project', async () => {
    const keep = { TEMP: process.env.TEMP, TMP: process.env.TMP, TMPDIR: process.env.TMPDIR };
    const set = (v) => {
      for (const k of Object.keys(keep)) process.env[k] = v;
    };
    try {
      const d = folder({ 'b.txt': 'b' });
      git(d, 'init', '-q', '-b', 'main');
      set(join(d, 'no-such-folder'));
      await assert.rejects(addProject(await inspectFolder(d), 'files', 'zm-baton', run, refused), /그대로 있다/);
      assert.equal(git(d, 'ls-tree', '-r', '--name-only', 'HEAD'), 'b.txt');
      assert.deepEqual(leftovers(d), []);
      const e = folder({ 'b.txt': 'b' });
      git(e, 'init', '-q', '-b', 'main');
      mkdirSync(join(e, 'scratch'));
      set(join(e, 'scratch'));
      await assert.rejects(addProject(await inspectFolder(e), 'files', 'zm-baton', run, refused), /그대로 있다/);
      assert.equal(git(e, 'ls-tree', '-r', '--name-only', 'HEAD'), 'b.txt');
      assert.equal(git(e, 'status', '--porcelain'), '');
    } finally {
      for (const [k, v] of Object.entries(keep)) {
        if (v === undefined) delete process.env[k];
        else process.env[k] = v;
      }
    }
  });
  test('an index.lock someone holds: nothing is made and their lock is left', async () => {
    const d = folder({ 'b.txt': 'b' });
    git(d, 'init', '-q', '-b', 'main');
    writeFileSync(join(d, '.git', 'index.lock'), '');
    await assert.rejects(addProject(await inspectFolder(d), 'files', 'zm-baton', run, refused), /다른 일을 하고 있다/);
    assert.throws(() => git(d, 'rev-parse', '--verify', '-q', 'HEAD'));
    assert.deepEqual(leftovers(d), ['index.lock']);
  });
});

describe('plan', () => {
  test('says each step in order', () => {
    assert.deepEqual(plan({ dir: 'C:\\p', root: null, hasCommit: false, entries: 0, notAllFiles: [] }, 'empty'), [
      'Git 저장소로 만든다(git init, 브랜치 main)',
      '빈 첫 커밋을 남긴다(파일은 커밋하지 않는다)',
      '이 PC의 저장소로 등록한다(zm-baton repo add)',
    ]);
    assert.match(plan({ dir: 'C:\\p', root: null, hasCommit: false, entries: 3 }, 'files')[1], /항목 3개/);
    assert.match(plan({ dir: 'C:\\p\\sub', root: 'C:\\p', hasCommit: true, entries: 0 }, 'empty')[0], /저장소 C:\\p 전체/);
  });
});

describe('register', () => {
  test('runs `repo add --top <root>` and gives back what it printed', async () => {
    const calls = [];
    const fake = async (file, args) => (calls.push([file, args]), { code: 0, stdout: '저장소를 등록했다: p (git:abc)\n', stderr: '' });
    assert.equal(await register('C:\\zm\\zm-baton.exe', 'C:\\p', fake), '저장소를 등록했다: p (git:abc)');
    assert.deepEqual(calls, [['C:\\zm\\zm-baton.exe', ['repo', 'add', '--top', 'C:\\p']]]);
  });
  test('its error is said as it is', async () => {
    const fake = async () => ({ code: 1, stdout: '', stderr: 'this device is not registered yet; run zm-baton login first\n' });
    await assert.rejects(register('zm-baton', 'C:\\p', fake), /저장소를 등록하지 못했다: this device is not registered yet/);
  });
  test('a command older than --top is said to be too old', async () => {
    const fake = async () => ({ code: 2, stdout: '', stderr: 'flag provided but not defined: -top\nUsage of repo add:\n' });
    await assert.rejects(register('zm-baton', 'C:\\p', fake), /zm-baton 명령이 이 앱보다 오래되어/);
  });
});
