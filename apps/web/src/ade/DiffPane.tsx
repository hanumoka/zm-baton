import type { AdeDiffResult } from '../adeApi';

type Props = {
  diff: AdeDiffResult | null;
  selectedFile: string;
  onSelectFile: (path: string) => void;
  onRefresh: () => void;
  busy: boolean;
};

/**
 * Right column of the ADE workspace: changed and untracked files in the selected worktree plus unified diff.
 */
export function DiffPane({ diff, selectedFile, onSelectFile, onRefresh, busy }: Props) {
  const files = diff?.files ?? [];

  return (
    <section className="ade-pane" aria-label="변경 파일과 Diff">
      <div className="ade-pane-head">
        <h2>변경 파일 ({files.length})</h2>
        <div className="ade-status-row">
          <a href="#inbox">릴레이 확인</a>
          <button type="button" className="btn sm" onClick={onRefresh} disabled={busy}>
            새로고침
          </button>
        </div>
      </div>
      <div className="ade-pane-body">
        {files.length === 0 ? (
          <p className="ade-sub">현재 Worktree에 변경된 파일이 없다.</p>
        ) : (
          <ul className="ade-list">
            <li>
              <button
                type="button"
                className={selectedFile === '' ? 'ade-file-btn is-selected' : 'ade-file-btn'}
                onClick={() => onSelectFile('')}
              >
                <span>전체 변경 보기</span>
                <span>{files.length}개</span>
              </button>
            </li>
            {files.map((f) => {
              const status = f.untracked ? '??' : f.status || '-';
              return (
                <li key={f.path}>
                  <button
                    type="button"
                    className={selectedFile === f.path ? 'ade-file-btn is-selected' : 'ade-file-btn'}
                    onClick={() => onSelectFile(f.path)}
                  >
                    <span>{f.path}</span>
                    <span>{status}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}

        {diff?.truncated && (
          <span className="ade-badge is-warn">Diff가 길어 앞부분만 표시한다</span>
        )}

        <pre className="ade-diff-pre" aria-label="Diff 내용">
          {diff?.diff ? diff.diff : '표시할 diff가 없다.'}
        </pre>
      </div>
    </section>
  );
}
