import { useState, type FormEvent } from 'react';
import type { AdeRepo, AdeWorktree } from '../adeApi';

type Props = {
  repos: AdeRepo[];
  selectedRepoKey: string;
  onSelectRepo: (repoKey: string) => void;
  worktrees: AdeWorktree[];
  selectedWorktreePath: string;
  onSelectWorktree: (path: string) => void;
  onRefresh: () => void;
  onCreateWorktree: (branch: string, baseRef: string) => Promise<void>;
  onRemoveWorktree: (worktreePath: string) => Promise<void>;
  busy: boolean;
};

/**
 * Left column of the ADE workspace: registered repositories and live Git worktrees read straight from
 * `git worktree list --porcelain`, so worktrees created or removed in external terminals appear at once.
 */
export function WorktreeList({
  repos,
  selectedRepoKey,
  onSelectRepo,
  worktrees,
  selectedWorktreePath,
  onSelectWorktree,
  onRefresh,
  onCreateWorktree,
  onRemoveWorktree,
  busy,
}: Props) {
  const [branch, setBranch] = useState('');
  const [baseRef, setBaseRef] = useState('');
  const [creating, setCreating] = useState(false);
  const [confirmRemovePath, setConfirmRemovePath] = useState<string | null>(null);

  async function submitCreate(e: FormEvent) {
    e.preventDefault();
    if (!branch.trim() || !selectedRepoKey) return;
    setCreating(true);
    try {
      await onCreateWorktree(branch.trim(), baseRef.trim());
      setBranch('');
      setBaseRef('');
    } finally {
      setCreating(false);
    }
  }

  return (
    <section className="ade-pane" aria-label="저장소와 Worktree 목록">
      <div className="ade-pane-head">
        <h2>Worktree</h2>
        <button type="button" className="btn sm" onClick={onRefresh} disabled={busy}>
          새로고침
        </button>
      </div>
      <div className="ade-pane-body">
        <div className="ade-field">
          <label htmlFor="ade-repo-select">등록된 저장소</label>
          <select
            id="ade-repo-select"
            value={selectedRepoKey}
            onChange={(e) => onSelectRepo(e.target.value)}
            disabled={repos.length === 0}
          >
            {repos.length === 0 ? (
              <option value="">등록된 저장소 없음</option>
            ) : (
              repos.map((r) => (
                <option key={r.repo_key} value={r.repo_key}>
                  {r.name ? `${r.name} (${r.repo_key})` : r.repo_key}
                </option>
              ))
            )}
          </select>
        </div>

        {worktrees.length === 0 ? (
          <p className="ade-sub">
            표시할 Worktree가 없다. 데스크톱 앱 메뉴 「zm-baton → 프로젝트 폴더 더하기…」나 터미널의 <code>zm-baton repo add</code>로
            저장소를 등록하면 여기에 나온다.
          </p>
        ) : (
          <ul className="ade-list">
            {worktrees.map((wt) => {
              const selected = wt.path === selectedWorktreePath;
              const label = wt.branch || (wt.detached ? '(detached HEAD)' : '(bare)');
              return (
                <li key={wt.path} className={selected ? 'ade-wt-item is-selected' : 'ade-wt-item'}>
                  <button
                    type="button"
                    className="ade-wt-btn"
                    aria-pressed={selected}
                    onClick={() => onSelectWorktree(wt.path)}
                  >
                    <span className="ade-wt-branch">{label}</span>
                    <span className="ade-wt-meta">{wt.head ? wt.head.slice(0, 8) : '-'}</span>
                  </button>
                  <div className="ade-wt-actions">
                    <span className="ade-badge">{wt.is_main ? '메인 체크아웃' : '작업 Worktree'}</span>
                    {!wt.is_main && confirmRemovePath !== wt.path && (
                      <button
                        type="button"
                        className="btn sm"
                        disabled={busy}
                        onClick={() => setConfirmRemovePath(wt.path)}
                      >
                        삭제
                      </button>
                    )}
                  </div>
                  {!wt.is_main && confirmRemovePath === wt.path && (
                    <div className="ade-inline-form" role="region" aria-label="Worktree 삭제 확인">
                      <span className="ade-wt-meta">
                        이 Worktree 폴더와 안의 ignore 파일(.env 등)이 함께 지워진다. 계속할까?
                      </span>
                      <div className="ade-status-row">
                        <button
                          type="button"
                          className="btn sm"
                          disabled={busy}
                          onClick={() => {
                            setConfirmRemovePath(null);
                            void onRemoveWorktree(wt.path);
                          }}
                        >
                          정말 삭제
                        </button>
                        <button
                          type="button"
                          className="btn sm"
                          onClick={() => setConfirmRemovePath(null)}
                        >
                          취소
                        </button>
                      </div>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        )}

        {selectedRepoKey && (
          <form className="ade-inline-form" onSubmit={(e) => void submitCreate(e)}>
            <div className="ade-field">
              <label htmlFor="ade-new-branch">새 Worktree 브랜치</label>
              <input
                id="ade-new-branch"
                value={branch}
                onChange={(e) => setBranch(e.target.value)}
                placeholder="work/feature-name"
                autoComplete="off"
                spellCheck={false}
              />
            </div>
            <div className="ade-field">
              <label htmlFor="ade-new-base">기준 ref (선택)</label>
              <input
                id="ade-new-base"
                value={baseRef}
                onChange={(e) => setBaseRef(e.target.value)}
                placeholder="HEAD"
                autoComplete="off"
                spellCheck={false}
              />
            </div>
            <button type="submit" className="btn primary sm" disabled={creating || busy || !branch.trim()}>
              {creating ? '만드는 중...' : '새 Worktree 만들기'}
            </button>
          </form>
        )}
      </div>
    </section>
  );
}
