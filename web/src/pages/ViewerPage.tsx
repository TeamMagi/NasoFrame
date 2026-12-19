import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link, useParams } from 'react-router';
import { readApiConfig } from '../api';
import type { ViewLabel } from '../contracts';
import { Button } from '../design';
import { commit, createHistory, redo, toEdits, undo, type ToolValues } from '../nose/history';
import { ToolPanel } from '../nose/ToolPanel';
import { TOOL_VIEWS } from '../nose/toolViews';
import { useNoseEditor } from '../nose/useNoseEditor';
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
  const onFrame = useCallback(() => handle.current?.invalidate(), []);
  const editor = useNoseEditor({ model: state.status === 'ready' ? state.model : null, rig: state.status === 'ready' ? state.rig : null, glbToRig: state.status === 'ready' ? state.glbToRig : null, rigVertexCount: state.status === 'ready' ? state.rigVertexCount : null, onFrame });
  const [history, setHistory] = useState(() => createHistory({}));
  const [preview, setPreview] = useState<ToolValues | null>(null);
  const previewRef = useRef<ToolValues | null>(null);
  const [cameraFollow, setCameraFollow] = useState(true);
  const values = preview ?? history.present;
  useEffect(() => { setHistory(createHistory({})); previewRef.current = null; setPreview(null); }, [source]);
  useEffect(() => {
    if (editor.state.status === 'ready') editor.setEdits(toEdits(editor.state.tools, values));
  }, [editor.state, editor.setEdits, values]);
  const onUndo = useCallback(() => { if (previewRef.current === null) setHistory((current) => undo(current)); }, []);
  const onRedo = useCallback(() => { if (previewRef.current === null) setHistory((current) => redo(current)); }, []);
  const [view, setView] = useState<ViewLabel | null>('front');
  const ready = state.status === 'ready';
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      const target = event.target;
      const editing = target instanceof HTMLElement && (target.isContentEditable || !!target.closest('input:not([type="range"]), select, textarea, [contenteditable]:not([contenteditable="false"])'));
      if (!ready || editing) return;
      if (event.ctrlKey && !event.altKey && !event.metaKey) {
        const key = event.key.toLowerCase();
        if (key === 'z' && !event.shiftKey) { event.preventDefault(); onUndo(); }
        else if ((key === 'z' && event.shiftKey) || (key === 'y' && !event.shiftKey)) { event.preventDefault(); onRedo(); }
        return;
      }
      if (event.altKey || event.metaKey || event.ctrlKey) return;
      if (event.key === '0') { event.preventDefault(); handle.current?.resetView(); }
      else {
        const index = Number(event.key) - 1;
        if (/^[1-6]$/.test(event.key) && VIEW_ORDER[index]) { event.preventDefault(); handle.current?.setView(VIEW_ORDER[index]); }
      }
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [ready, onUndo, onRedo]);
  return <section className={styles.page}>
    <h1>{t('pages.viewer.title')}</h1>
    {source?.kind === 'sample' && <p>{t('viewer.sample')}</p>}
    {!source && <p>{t('viewer.empty')} <Link to="/isler">{t('pages.jobs.title')}</Link></p>}
    {state.status === 'loading' && <p role="status">{t('app.loading')}</p>}
    {state.status === 'error' && <div role="alert"><p>{t(`viewer.errors.${state.reason}`)}</p><Button variant="primary" onClick={() => setAttempt((value) => value + 1)}>{t('viewer.retry')}</Button></div>}
    <div className={styles.workspace}><div className={styles.main}>
    <div className={styles.canvas}><ViewerCanvas ref={handle} model={ready ? state.model : null} onViewChange={setView} /></div>
    <div className={styles.controls} role="group" aria-label={t('viewer.views')}>
      {VIEW_ORDER.map((item, index) => <Button key={item} variant="secondary" disabled={!ready} aria-pressed={view === item} aria-keyshortcuts={String(index + 1)} onClick={() => handle.current?.setView(item)}>{t(`viewer.labels.${item}`)} <span className={styles.shortcut} aria-hidden="true">{index + 1}</span></Button>)}
      <Button variant="ghost" disabled={!ready} aria-keyshortcuts="0" onClick={() => handle.current?.resetView()}>{t('viewer.reset')}</Button>
    </div>
    </div><ToolPanel state={editor.state} values={values} canUndo={history.canUndo && preview === null} canRedo={history.canRedo && preview === null} onUndo={onUndo} onRedo={onRedo} cameraFollow={cameraFollow} onCameraFollowChange={setCameraFollow}
      onChange={(next, options) => { if (options.commit) { setHistory((current) => commit(current, next)); previewRef.current = null; setPreview(null); } else { previewRef.current = next; setPreview(next); } }}
      onToolFocus={(tool) => { const target = TOOL_VIEWS[tool]; if (cameraFollow && target && VIEW_ORDER.includes(target)) handle.current?.setView(target); }} />
    </div>
    {import.meta.env.DEV && <div className={styles.file}><span>{t('viewer.development')}</span><input className={styles.fileInput} id={fileId} type="file" accept=".glb,model/gltf-binary" onChange={(event) => { const selected = event.target.files?.[0]; if (selected) setSelection({ file: selected, jobId }); event.target.value = ''; }} /><label htmlFor={fileId}>{t('viewer.openFile')}</label></div>}
  </section>;
}
