import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link, useNavigate, useParams } from 'react-router';
import { ApiError } from '../api';
import { describeApiError } from '../api/errors';
import { useApi } from '../api/ApiContext';
import type { CaptureValidation, JobStatusResponse, StageKind } from '../contracts';
import { Button } from '../design';
import { jobRequest, rememberJob, sessionJobs } from '../jobs/store';
import styles from '../jobs/Jobs.module.css';

const stages: StageKind[] = ['ingest', 'perceive', 'fit', 'refine', 'texture', 'package'];
const terminal = (state: JobStatusResponse['state']) => state === 'succeeded' || state === 'failed' || state === 'cancelled';

export function JobsPage() {
  const { t } = useTranslation();
  const { jobId } = useParams();
  const api = useApi();
  const navigate = useNavigate();
  const [status, setStatus] = useState<JobStatusResponse | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [validationError, setValidationError] = useState<string | null>(null);
  const [validation, setValidation] = useState<CaptureValidation | null>(null);
  const [cancelPending, setCancelPending] = useState(false);
  const [busy, setBusy] = useState(false);
  const [revision, setRevision] = useState(0);
  const activeJobRef = useRef(jobId);
  activeJobRef.current = jobId;
  const cancelController = useRef<AbortController | null>(null);
  const ids = sessionJobs();
  if (jobId && !ids.includes(jobId)) { ids.unshift(jobId); if (ids.length > 50) ids.pop(); }

  useEffect(() => () => { cancelController.current?.abort(); cancelController.current = null; }, [jobId]);

  useEffect(() => {
    setStatus(null); setMessage(null); setError(null); setCancelPending(false); setValidation(null); setValidationError(null);
    if (!jobId) return;
    const controller = new AbortController();
    void (async () => {
      try {
        const initial = await api.getJob(jobId, controller.signal);
        if (controller.signal.aborted) return;
        setStatus(initial);
        if (terminal(initial.state)) return;
        let latestState: JobStatusResponse['state'] = initial.state;
        await api.subscribe(jobId, (event) => {
          if (controller.signal.aborted) return;
          latestState = event.state;
          setStatus((old) => old ? { ...old, state: event.state, stage: event.stage, stage_progress: event.stage_progress, error: event.error } : old);
          if (event.message) setMessage(event.message);
          if (terminal(event.state)) setCancelPending(false);
        }, { signal: controller.signal });
        if (!controller.signal.aborted && !terminal(latestState)) {
          const fresh = await api.getJob(jobId, controller.signal);
          if (!controller.signal.aborted) {
            setStatus((old) => old && terminal(old.state) ? old : fresh);
            if (terminal(fresh.state)) setCancelPending(false);
          }
        }
      } catch (failure: unknown) { if (!controller.signal.aborted) setError(describeApiError(failure).key); }
    })();
    return () => controller.abort();
  }, [api, jobId, revision]);

  useEffect(() => {
    if (!jobId || status?.state !== 'succeeded') return;
    const controller = new AbortController();
    setValidationError(null);
    void api.getValidation(jobId, controller.signal).then((report) => { if (!controller.signal.aborted) setValidation(report); })
      .catch((failure: unknown) => { if (!controller.signal.aborted) setValidationError(describeApiError(failure).key); });
    return () => controller.abort();
  }, [api, jobId, status?.state]);

  async function cancel() {
    if (!jobId || cancelController.current) return;
    const controller = new AbortController();
    cancelController.current = controller;
    const active = () => !controller.signal.aborted && activeJobRef.current === jobId;
    setCancelPending(true); setError(null);
    try {
      const next = await api.cancelJob(jobId, controller.signal);
      if (!active()) return;
      setStatus((old) => old && terminal(old.state) ? old : next);
      if (terminal(next.state)) setCancelPending(false);
    } catch (failure: unknown) {
      if (!active()) return;
      if (failure instanceof ApiError && failure.status === 409) {
        try {
          const fresh = await api.getJob(jobId, controller.signal);
          if (active()) setStatus(fresh);
        } catch (refreshFailure: unknown) { if (active()) setError(describeApiError(refreshFailure).key); }
      } else setError(describeApiError(failure).key);
      if (active()) setCancelPending(false);
    } finally {
      if (cancelController.current === controller) cancelController.current = null;
    }
  }
  async function retry() {
    if (!jobId) return;
    const request = jobRequest(jobId);
    if (!request) return;
    setBusy(true); setError(null);
    try { const created = await api.createJob(request); rememberJob(created.jobId, request); void navigate(`/isler/${encodeURIComponent(created.jobId)}`); }
    catch (failure: unknown) { setError(describeApiError(failure).key); }
    finally { setBusy(false); }
  }
  const progress = Math.min(100, Math.max(0, Math.round((status?.stage_progress ?? 0) * 100)));
  return <div className={styles.page}>
    <h1>{t('pages.jobs.title')}</h1>
    <div><h2>{t('jobs.session')}</h2><p className={styles.muted}>{t('jobs.sessionHelp')}</p>{ids.length ? <ul>{ids.map((id) => <li key={id}><Link to={`/isler/${encodeURIComponent(id)}`}>{id}</Link></li>)}</ul> : <p>{t('jobs.empty')}</p>}</div>
    <p role="status" aria-live="polite" aria-atomic="true">{status && <><span className={styles.badge}>{t(`jobs.states.${status.state}`)}</span>{message && ` — ${message}`}</>}</p>
    {jobId && <section aria-label={t('jobs.details')}><h2>{t('jobs.details')}: {jobId}</h2>
      {error && <div role="alert" className={styles.error}>{t(error)} <Button variant="secondary" onClick={() => setRevision((value) => value + 1)}>{t('upload.retry')}</Button></div>}
      {!status && !error && <p role="status">{t('app.loading')}</p>}
      {status && <>
        <ol className={styles.stages}>{stages.map((stage) => <li aria-current={status.stage === stage ? 'step' : undefined} className={status.stage === stage ? styles.active : undefined} key={stage}>{t(`jobs.stages.${stage}`)}{status.stage === stage && ` — ${progress}%`}</li>)}</ol>
        <div className={styles.progress} role="progressbar" aria-label={status.stage ? `${t('jobs.progress')} — ${t(`jobs.stages.${status.stage}`)}` : t('jobs.progress')} aria-valuemin={0} aria-valuemax={100} aria-valuenow={status.stage_progress == null ? undefined : progress} aria-valuetext={status.stage ? `${t(`jobs.stages.${status.stage}`)}${status.stage_progress == null ? '' : ` — ${progress}%`}` : t(`jobs.states.${status.state}`)}><div className={styles.progressFill} style={{ width: `${progress}%` }} /></div>
        {!terminal(status.state) && <Button onClick={() => void cancel()} disabled={cancelPending}>{t(cancelPending ? 'jobs.cancelling' : 'jobs.cancel')}</Button>}
        {status.state === 'failed' && <div role="alert" className={styles.error}><p>{t(status.error ? `errors.${status.error.code}` : 'errors.unknown')}</p>{status.error?.retryable && jobRequest(jobId) && <Button onClick={() => void retry()} disabled={busy}>{t('upload.retry')}</Button>}</div>}
        {status.state === 'succeeded' && <><p><Link to={`/goruntuleyici/${encodeURIComponent(jobId)}`}>{t('jobs.openModel')}</Link></p><h3>{t('jobs.validation')}</h3>
          {validationError ? <p role="alert" className={styles.error}>{t(validationError)}</p> : validation ? <>{validation.issues.length === 0 && <p>{t('jobs.noIssues')}</p>}{(['blocking', 'warning'] as const).map((severity) => { const issues = validation.issues.filter((issue) => issue.severity === severity); return issues.length > 0 && <div key={severity}><h4>{t(`jobs.severity.${severity}`)}</h4><ul>{issues.map((issue, index) => <li key={`${issue.code}-${index}`}>{t(`issues.${issue.code}`)}{issue.view && ` — ${t(`viewer.labels.${issue.view}`)}`}</li>)}</ul></div>; })}</> : <p>{t('jobs.noReport')}</p>}
        </>}
      </>}
    </section>}
  </div>;
}
