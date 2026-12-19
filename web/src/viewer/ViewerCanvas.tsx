import { useEffect, useImperativeHandle, useRef, useState } from 'react';
import type { JSX, Ref } from 'react';
import { useTranslation } from 'react-i18next';
import type { ViewLabel } from '../contracts';
import { createViewerEngine } from './engine';
import type { ViewerEngine } from './engine';
import type { LoadedModel } from './loadModel';
import styles from './ViewerCanvas.module.css';

export interface ViewerHandle {
  invalidate(): void;
  setView(view: ViewLabel): void;
  resetView(): void;
}

export function ViewerCanvas({ model, onViewChange, ref }: {
  model: LoadedModel | null;
  onViewChange?: (view: ViewLabel | null) => void;
  ref?: Ref<ViewerHandle>;
}): JSX.Element {
  const containerRef = useRef<HTMLDivElement>(null);
  const engineRef = useRef<ViewerEngine | null>(null);
  const callbackRef = useRef(onViewChange);
  const [failed, setFailed] = useState(false);
  const { t } = useTranslation();

  useEffect(() => {
    callbackRef.current = onViewChange;
  }, [onViewChange]);

  useImperativeHandle(ref, () => ({
    invalidate: () => engineRef.current?.invalidate(),
    setView: (view) => engineRef.current?.setView(view),
    resetView: () => engineRef.current?.resetView(),
  }), []);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    let active = true;
    let engine: ViewerEngine;
    try {
      engine = createViewerEngine(container, {
        onViewChange: (view) => callbackRef.current?.(view),
        onContextChange: (available) => {
          if (active) setFailed(!available);
        },
      });
      engineRef.current = engine;
      setFailed(false);
    } catch {
      setFailed(true);
      return;
    }
    return () => {
      active = false;
      engineRef.current = null;
      engine.dispose();
    };
  }, []);

  useEffect(() => {
    engineRef.current?.setModel(model);
  }, [model]);

  return <div ref={containerRef} className={styles.container} role="region" aria-label={t('viewer.canvas')}>
    {failed && <p role="alert" className={styles.error}>{t('viewer.webglError')}</p>}
  </div>;
}
