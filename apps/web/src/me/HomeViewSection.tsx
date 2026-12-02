import { useEffect, useState } from 'react';
import {
  explanationApi,
  HOME_VIEW_OPTIONS,
  type HomeViewPref,
  type UnderstandingCheck,
} from '../explanationApi';
import { at } from '../workModel';

type Props = {
  currentPref: HomeViewPref;
  onPrefChanged?: (next: HomeViewPref) => void;
  initialChecks?: UnderstandingCheck[];
};

/**
 * Option D start-screen preference selector (DEC-0246 §4) and strictly owner-only
 * personal understanding check history (DEC-0092 §4, DEC-0248) rendered inside #me.
 */
export function HomeViewSection({ currentPref, onPrefChanged, initialChecks }: Props) {
  const [pref, setPref] = useState<HomeViewPref>(currentPref);
  const [saving, setSaving] = useState(false);
  const [savedMsg, setSavedMsg] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [checks, setChecks] = useState<UnderstandingCheck[]>(initialChecks ?? []);

  const [historyError, setHistoryError] = useState(false);
  const [historyLoaded, setHistoryLoaded] = useState(initialChecks !== undefined);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    setPref(currentPref);
  }, [currentPref]);

  useEffect(() => {
    if (initialChecks !== undefined) return;
    const ctl = new AbortController();
    setHistoryLoaded(false);
    setHistoryError(false);
    explanationApi
      .myChecks(ctl.signal, 10)
      .then((list) => { if (!ctl.signal.aborted) setChecks(list); })
      .catch(() => { if (!ctl.signal.aborted) setHistoryError(true); })
      .finally(() => { if (!ctl.signal.aborted) setHistoryLoaded(true); });
    return () => ctl.abort();
  }, [initialChecks, attempt]);

  async function choose(next: HomeViewPref) {
    if (next === pref || saving) return;
    setSaving(true);
    setErr(null);
    setSavedMsg(null);
    try {
      await explanationApi.setHomeViewPref(next);
      setPref(next);
      onPrefChanged?.(next);
      setSavedMsg('시작 화면 설정을 저장했다.');
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      <section className="dt-sec" aria-label="시작 화면 설정">
        <h2 className="me-h">시작 화면</h2>
        <p className="me-note">앱을 열 때 처음 볼 화면을 고르세요.</p>
        <ul className="home-pref-list">
          {HOME_VIEW_OPTIONS.map((opt) => {
            const selected = pref === opt.value;
            return (
              <li key={opt.value}>
                <label className={selected ? 'home-pref-opt is-selected' : 'home-pref-opt'}>
                  <input
                    type="radio"
                    name="home_view_pref"
                    value={opt.value}
                    checked={selected}
                    aria-disabled={saving}
                    onChange={() => void choose(opt.value)}
                  />
                  <div>
                    <strong>{opt.label}</strong>
                    <span>{opt.description}</span>
                  </div>
                </label>
              </li>
            );
          })}
        </ul>
        {savedMsg && <p role="status" className="exp-note-hint">{savedMsg}</p>}
        {err && (
          <p role="alert" className="exp-note-hint">
            {err}
          </p>
        )}
      </section>

      <section className="dt-sec" aria-label="내 이해 확인 기록">
        <h2 className="me-h">
          내 이해 확인 기록 {historyLoaded && !historyError && <span className="n num">{checks.length}</span>}
        </h2>
        <p className="me-note">최근 10건입니다. 확인 메모는 본인만 볼 수 있습니다.</p>
        {!historyLoaded ? <p role="status">기록을 불러오는 중…</p> : historyError ? (
          <p role="alert">이해 확인 기록을 읽을 수 없습니다. <button type="button" className="btn sm" onClick={() => setAttempt(n => n + 1)}>다시 읽기</button></p>
        ) : checks.length === 0 ? (
          <p className="dt-none">아직 기록한 이해 확인이 없다.</p>
        ) : (
          <ol className="wd-hist">
            {checks.map((c) => (
              <li key={c.id}>
                <span>
                  {c.risk_tier === 'critical_hotspot' ? '핵심 변경 확인' : '일반 변경 확인'} (판본 {c.confirmed_revision})
                  {c.confirm_note ? ` — ${c.confirm_note}` : ''}
                </span>
                <code>{c.explanation_card_id}</code>
                <time dateTime={c.confirmed_at}>{at(c.confirmed_at)}</time>
              </li>
            ))}
          </ol>
        )}
      </section>
    </>
  );
}
