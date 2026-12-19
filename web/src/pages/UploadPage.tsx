import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router';
import { ApiError } from '../api/types';
import { describeApiError } from '../api/errors';
import { useApi } from '../api/ApiContext';
import type { JobRequest, UploadInfo, ViewLabel } from '../contracts';
import { Button } from '../design';
import { rememberJob } from '../jobs/store';
import styles from '../jobs/Jobs.module.css';

const views: ViewLabel[] = ['front', 'left_oblique', 'right_oblique', 'left_profile', 'right_profile', 'basal'];
type Selection = { included: boolean; view: ViewLabel | null };

export function UploadPage() {
  const { t, i18n } = useTranslation();
  const api = useApi();
  const navigate = useNavigate();
  const [uploads, setUploads] = useState<UploadInfo[]>([]);
  const [selection, setSelection] = useState<Record<string, Selection>>({});
  const [quality, setQuality] = useState<JobRequest['quality']>('high');
  const [loading, setLoading] = useState(true);
  const [starting, setStarting] = useState(false);
  const startingRef = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const [unavailable, setUnavailable] = useState(false);
  const [startError, setStartError] = useState(false);
  const [revision, setRevision] = useState(0);
  const refresh = useCallback(() => setRevision((value) => value + 1), []);

  useEffect(() => {
    const controller = new AbortController();
    setLoading(true); setError(null); setUnavailable(false); setStartError(false);
    void api.listUploads(controller.signal).then((items) => {
      if (controller.signal.aborted) return;
      setUploads(items);
      setSelection((previous) => Object.fromEntries(items.map((item) => [item.id, previous[item.id] ?? { included: false, view: item.view }])));
    }).catch((failure: unknown) => {
      if (controller.signal.aborted) return;
      if (failure instanceof ApiError && failure.kind === 'http' && failure.status === 404 && failure.info?.code === 'not_found') setUnavailable(true);
      else setError(describeApiError(failure).key);
    })
      .finally(() => { if (!controller.signal.aborted) setLoading(false); });
    return () => controller.abort();
  }, [api, revision]);

  useEffect(() => {
    const controller = new AbortController();
    let pending = false;
    const timer = setInterval(() => {
      if (document.hidden || pending) return;
      pending = true;
      void api.listUploads(controller.signal).then((items) => {
        if (controller.signal.aborted || document.hidden) return;
        setUploads(items);
        setSelection((previous) => Object.fromEntries(items.map((item) => [item.id, previous[item.id] ?? { included: false, view: item.view }])));
      }).catch(() => undefined).finally(() => { pending = false; });
    }, 3000);
    return () => { clearInterval(timer); controller.abort(); };
  }, [api]);

  const groups = [...new Map(uploads.map((item) => [item.capture_id, uploads.filter((other) => other.capture_id === item.capture_id)])).entries()];

  const selected = uploads.filter((item) => selection[item.id]?.included);
  async function start() {
    if (startingRef.current || selected.length === 0) return;
    startingRef.current = true;
    const request: JobRequest = { schema_version: 1, quality, media: selected.map((item) => ({ file_id: item.file_id, kind: item.kind, view: selection[item.id]?.view ?? null })) };
    setStarting(true); setError(null);
    try { const created = await api.createJob(request); rememberJob(created.jobId, request); void navigate(`/isler/${encodeURIComponent(created.jobId)}`); }
    catch (failure: unknown) { setStartError(true); setError(describeApiError(failure).key); }
    finally { startingRef.current = false; setStarting(false); }
  }
  return <div className={styles.page}>
    <h1>{t('pages.upload.title')}</h1>
    <div className={styles.toolbar}><p>{t('upload.intro')}</p><Button variant="secondary" onClick={refresh} disabled={loading}>{t('upload.refresh')}</Button></div>
    {loading && <p role="status">{t('app.loading')}</p>}
    {error && <div role="alert" className={styles.error}>{t(error)} <Button variant="secondary" disabled={starting || (startError && selected.length === 0)} onClick={() => { if (startError) void start(); else refresh(); }}>{t('upload.retry')}</Button></div>}
    {!loading && unavailable && <p role="status">{t('upload.unavailable')}</p>}
    {!loading && !error && !unavailable && uploads.length === 0 && <div><h2>{t('upload.empty')}</h2><p>{t('upload.emptyHelp')}</p></div>}
    {!unavailable && uploads.length > 0 && <>
      {groups.map(([captureId, items]) => <section key={captureId}><h2>{t('devices.captureSet')} · {items[0]?.device_name || t('upload.unknownDevice')} · {new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date((items[0]?.completed_at ?? 0) * 1000))}</h2><ul className={styles.list}>{items.map((item) => <li className={styles.row} key={item.id}>
        <label><input type="checkbox" checked={selection[item.id]?.included ?? false} onChange={(event) => setSelection((old) => ({ ...old, [item.id]: { included: event.target.checked, view: old[item.id]?.view ?? item.view } }))} /> {t('upload.include')}</label>
        <div className={styles.details}><strong>{item.device_name || t('upload.unknownDevice')}</strong><span className={styles.muted}>{new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(item.completed_at * 1000))} · {t(`upload.kinds.${item.kind}`)} · {new Intl.NumberFormat(i18n.language, { style: 'unit', unit: item.size >= 1048576 ? 'megabyte' : 'kilobyte', maximumFractionDigits: 1 }).format(item.size / (item.size >= 1048576 ? 1048576 : 1024))}</span></div>
        <label className={styles.field}>{t('upload.view')}<select value={selection[item.id]?.view ?? ''} onChange={(event) => { const view = views.find((value) => value === event.target.value) ?? null; setSelection((old) => ({ ...old, [item.id]: { included: old[item.id]?.included ?? false, view } })); }}><option value="">{t('upload.unspecified')}</option>{views.map((view) => <option key={view} value={view}>{t(`viewer.labels.${view}`)}</option>)}</select></label>
      </li>)}</ul></section>)}
      <label className={styles.field}>{t('upload.quality')}<select value={quality} onChange={(event) => setQuality(event.target.value === 'fast' ? 'fast' : 'high')}><option value="fast">{t('upload.fast')}</option><option value="high">{t('upload.high')}</option></select></label>
      {selected.some((item) => !selection[item.id]?.view) && <p className={styles.warning}>{t('upload.viewWarning')}</p>}
      <div><Button onClick={() => void start()} disabled={selected.length === 0 || starting}>{t('upload.start')}</Button></div>
    </>}
  </div>;
}
