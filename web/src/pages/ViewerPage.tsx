import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link, useParams } from 'react-router';
import { readApiConfig } from '../api';
import type { ViewLabel } from '../contracts';
import { Button } from '../design';
import { ViewerCanvas, type ViewerHandle } from '../viewer/ViewerCanvas';
import { useViewerModel, type ViewerSource } from '../viewer/useViewerModel';
import { VIEW_ORDER } from '../viewer/views';
import styles from './ViewerPage.module.css';

export function ViewerPage() {
  const { t } = useTranslation();
  const { jobId } = useParams();
  const fileId = useId();
  const [selection, setSelection] = useState<{ file: File; jobId: string | undefined } | null>(null);
  const file = selection && selection.jobId === jobId ? selection.file : null;
  const [attempt, setAttempt] = useState(0);
  const source = useMemo<ViewerSource>(() => file ? { kind: 'file', file } : jobId ? { kind: 'job', jobId } : readApiConfig().mode === 'mock' ? { kind: 'sample' } : null, [file, jobId]);
  const state = useViewerModel(source, attempt);
  const handle = useRef<ViewerHandle>(null);
  const [view, setView] = useState<ViewLabel | null>('front');
  const ready = state.status === 'ready';
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      const target = event.target;
      if (!ready || event.ctrlKey || event.altKey || event.metaKey || (target instanceof HTMLElement && (target.isContentEditable || !!target.closest('input, select, textarea, [contenteditable]:not([contenteditable="false"])')))) return;
      if (event.key === '0') { event.preventDefault(); handle.current?.resetView(); }
      else {
        const index = Number(event.key) - 1;
        if (/^[1-6]$/.test(event.key) && VIEW_ORDER[index]) { event.preventDefault(); handle.current?.setView(VIEW_ORDER[index]); }
      }
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [ready]);
  return <section className={styles.page}>
    <h1>{t('pages.viewer.title')}</h1>
    {source?.kind === 'sample' && <p>{t('viewer.sample')}</p>}
    {!source && <p>{t('viewer.empty')} <Link to="/isler">{t('pages.jobs.title')}</Link></p>}
    {state.status === 'loading' && <p role="status">{t('app.loading')}</p>}
    {state.status === 'error' && <div role="alert"><p>{t(`viewer.errors.${state.reason}`)}</p><Button variant="primary" onClick={() => setAttempt((value) => value + 1)}>{t('viewer.retry')}</Button></div>}
    <div className={styles.canvas}><ViewerCanvas ref={handle} model={ready ? state.model : null} onViewChange={setView} /></div>
    <div className={styles.controls} role="group" aria-label={t('viewer.views')}>
      {VIEW_ORDER.map((item, index) => <Button key={item} variant="secondary" disabled={!ready} aria-pressed={view === item} aria-keyshortcuts={String(index + 1)} onClick={() => handle.current?.setView(item)}>{t(`viewer.labels.${item}`)} <span className={styles.shortcut} aria-hidden="true">{index + 1}</span></Button>)}
      <Button variant="ghost" disabled={!ready} aria-keyshortcuts="0" onClick={() => handle.current?.resetView()}>{t('viewer.reset')}</Button>
    </div>
    {import.meta.env.DEV && <div className={styles.file}><span>{t('viewer.development')}</span><input className={styles.fileInput} id={fileId} type="file" accept=".glb,model/gltf-binary" onChange={(event) => { const selected = event.target.files?.[0]; if (selected) setSelection({ file: selected, jobId }); event.target.value = ''; }} /><label htmlFor={fileId}>{t('viewer.openFile')}</label></div>}
  </section>;
}
