import { useEffect, useState, type FormEvent } from 'react';
import {
  confirmProblem,
  explanationApi,
  type ExplanationCard,
} from '../explanationApi';
import { ApiError } from '../workApi';

type Props = {
  reviewId: string;
  workItemId?: string;
  initialCard?: ExplanationCard | null;
  open?: boolean;
  api?: Pick<typeof explanationApi, 'byReview' | 'create' | 'confirm'>;
  onConfirmed?: () => void;
};

/**
 * ExplanationCard + 2-tier understanding check embedded inside ReviewDetail (V20, DEC-0248).
 *
 * Failure safety: if generation or loading fails, manual diff review stays completely unblocked
 * and a retry/generate button is offered.
 */
export function ExplanationCardPanel({ reviewId, workItemId, initialCard, open = true, api = explanationApi, onConfirmed }: Props) {
  const [card, setCard] = useState<ExplanationCard | null>(initialCard ?? null);
  const [loaded, setLoaded] = useState(initialCard !== undefined);
  const [note, setNote] = useState('');
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const [readAttempt, setReadAttempt] = useState(0);

  useEffect(() => {
    if (initialCard !== undefined && readAttempt === 0) return;
    setLoaded(false);
    const ctl = new AbortController();
    api
      .byReview(reviewId, ctl.signal)
      .then((c) => {
        setCard(c);
        setLoaded(true);
        setErr(null);
      })
      .catch((e: unknown) => {
        if (ctl.signal.aborted) return;
        setLoaded(true);
        if (e instanceof ApiError && e.status === 404) {
          setCard(null);
          setErr(null);
        } else {
          setErr(e instanceof Error ? e.message : String(e));
        }
      });
    return () => ctl.abort();
  }, [reviewId, initialCard, api, readAttempt]);

  async function handleGenerate() {
    setBusy(true);
    setErr(null);
    try {
      const created = await api.create({ review_item_id: reviewId, work_item_id: workItemId });
      setCard(created);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function handleConfirm(e: FormEvent) {
    e.preventDefault();
    if (!card) return;
    const problem = confirmProblem(card.risk_tier, note);
    if (problem) {
      setErr(problem);
      return;
    }
    setBusy(true);
    setErr(null);
    try {
      const out = await api.confirm(card.id, {
        confirm_note: note.trim() || undefined,
        confirmed_revision: card.revision,
      });
      setCard(out.card);
      setNote('');
      onConfirmed?.();
    } catch (ex) {
      setErr(ex instanceof Error ? ex.message : String(ex));
    } finally {
      setBusy(false);
    }
  }

  if (!loaded) {
    return (
      <section className="dt-sec" aria-label="변경 해설 카드">
        <h3>변경 해설과 이해 확인</h3>
        <p className="exp-note-hint">해설 카드를 불러오는 중...</p>
      </section>
    );
  }

  if (!card) {
    return (
      <section className="dt-sec" aria-label="변경 해설 카드">
        <h3>변경 해설과 이해 확인</h3>
        <div className="exp-card">
          <p className="exp-note-hint">
            {err
              ? `해설 카드를 읽지 못했다(${err}). 아래 수동 diff 검토는 그대로 진행할 수 있다.`
              : !open ? '판정이 끝난 검토입니다. 아래에서 검토 결과를 볼 수 있습니다.' : '아직 이 검토의 해설 카드가 없다. 아래 수동 diff를 바로 보거나 해설 카드를 만들 수 있다.'}
          </p>
          {(err || open) && <div className="exp-check-row">
            <button type="button" className="btn sm" onClick={() => err ? setReadAttempt(n => n + 1) : void handleGenerate()} disabled={busy}>
              {busy ? '만드는 중...' : err ? '해설 다시 읽기' : '해설 카드 만들기'}
            </button>
          </div>}
        </div>
      </section>
    );
  }

  const isCritical = card.risk_tier === 'critical_hotspot';
  const problem = confirmProblem(card.risk_tier, note);

  return (
    <section className="dt-sec" aria-label="변경 해설 카드">
      <h3>변경 해설과 이해 확인</h3>
      <div className="exp-card">
        <div className="exp-head">
          <span className={isCritical ? 'exp-tier is-critical' : 'exp-tier'}>
            {isCritical ? '핵심 변경 · 5자 이상 확인 메모 필요' : '일반 변경 · 1클릭 이해 확인'}
          </span>
          <span className="exp-note-hint">판본 {card.revision}</span>
        </div>

        <p className="exp-summary">{card.intent_summary}</p>

        {card.logical_cohorts.length > 0 && (
          <ol className="exp-cohorts">
            {card.logical_cohorts.map((c) => (
              <li key={c.order} className="exp-cohort">
                <div className="exp-cohort-title">
                  {c.order}. {c.title}
                </div>
                <p className="exp-cohort-why">{c.rationale}</p>
                {c.files.length > 0 && (
                  <ul className="hr-files">
                    {c.files.map((f) => (
                      <li key={f}>
                        <code>{f}</code>
                      </li>
                    ))}
                  </ul>
                )}
              </li>
            ))}
          </ol>
        )}

        {card.mermaid_diagram && (
          <details>
            <summary>변경 구조도 보기</summary>
            <figure className="exp-tree" aria-label="변경 대상과 검토 순서">
              <figcaption>{card.intent_summary.split('\n')[0]}</figcaption>
              <ol>
                {card.logical_cohorts.map((group) => <li key={group.order}>{group.title}</li>)}
              </ol>
            </figure>
            <details>
              <summary>Mermaid 원문 보기</summary>
              <pre className="exp-diagram">{card.mermaid_diagram}</pre>
            </details>
          </details>
        )}

        <div className="exp-check-box">
          {card.my_check ? (
            <p className="exp-note-hint">
              이해 확인 완료(판본 {card.my_check.confirmed_revision})
              {card.my_check.confirm_note ? ` — "${card.my_check.confirm_note}"` : ''}. 개인 이해 기록은 본인만 열람한다.
            </p>
          ) : (
            <form onSubmit={(e) => void handleConfirm(e)}>
              <label htmlFor={`exp-note-${card.id}`} className="exp-note-hint">
                {isCritical ? '핵심 확인 메모 (최소 5자, 본인만 열람)' : '확인 메모 (선택, 본인만 열람)'}
              </label>
              <textarea
                id={`exp-note-${card.id}`}
                value={note}
                onChange={(e) => setNote(e.target.value)}
                placeholder={isCritical ? '핵심 변경 의도와 영향 범위를 한 줄로 적는다(5자 이상)' : '메모 없이 바로 확인할 수 있다'}
              />
              {err && (
                <p role="alert" className="exp-note-hint">
                  {err}
                </p>
              )}
              <div className="exp-check-row">
                <button type="submit" className="btn primary sm" disabled={busy || problem !== null}>
                  {busy ? '기록 중...' : isCritical ? '핵심 이해 확인 기록' : '1클릭 이해 확인'}
                </button>
                {problem && <span className="exp-note-hint">{problem}</span>}
              </div>
            </form>
          )}
        </div>
      </div>
    </section>
  );
}
