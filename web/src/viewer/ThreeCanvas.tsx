import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { BufferGeometry, Material, Texture, WebGLRenderer } from 'three';
import { createScene } from './scene';
import styles from './ThreeCanvas.module.css';

export function ThreeCanvas() {
  const containerRef = useRef<HTMLDivElement>(null);
  const [failed, setFailed] = useState(false);
  const { t } = useTranslation();

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    let renderer: WebGLRenderer;
    try {
      renderer = new WebGLRenderer({ antialias: true });
    } catch {
      setFailed(true);
      return;
    }
    setFailed(false);

    const { scene, camera } = createScene();
    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    container.appendChild(renderer.domElement);
    const resize = () => {
      const { width, height } = container.getBoundingClientRect();
      camera.aspect = Math.max(width, 1) / Math.max(height, 1);
      camera.updateProjectionMatrix();
      renderer.setSize(Math.max(width, 1), Math.max(height, 1));
    };
    const observer = new ResizeObserver(resize);
    observer.observe(container);
    resize();

    let frame = 0;
    let stopped = false;
    const animate = () => {
      if (stopped) return;
      renderer.render(scene, camera);
      frame = requestAnimationFrame(animate);
    };
    const stop = () => {
      stopped = true;
      cancelAnimationFrame(frame);
    };
    const onContextLost = (event: Event) => {
      event.preventDefault();
      stop();
      renderer.domElement.hidden = true;
      // Genel canvas görüntüleme kuralı hidden özelliğini geçersiz kılabilir.
      renderer.domElement.style.display = 'none';
      setFailed(true);
    };
    const onContextRestored = () => {
      setFailed(false);
      renderer.domElement.hidden = false;
      renderer.domElement.style.removeProperty('display');
      resize();
      stop();
      stopped = false;
      frame = requestAnimationFrame(animate);
    };
    renderer.domElement.addEventListener('webglcontextlost', onContextLost);
    renderer.domElement.addEventListener('webglcontextrestored', onContextRestored);
    frame = requestAnimationFrame(animate);

    return () => {
      stop();
      observer.disconnect();
      renderer.domElement.removeEventListener('webglcontextlost', onContextLost);
      renderer.domElement.removeEventListener('webglcontextrestored', onContextRestored);
      const disposed = new Set<BufferGeometry | Material | Texture>();
      const dispose = (resource: BufferGeometry | Material | Texture) => {
        if (disposed.has(resource)) return;
        disposed.add(resource);
        resource.dispose();
      };
      scene.traverse((object) => {
        if ('geometry' in object && object.geometry instanceof BufferGeometry) dispose(object.geometry);
        if (!('material' in object)) return;
        const materials = Array.isArray(object.material) ? object.material : [object.material];
        for (const material of materials) {
          if (!(material instanceof Material)) continue;
          for (const value of Object.values(material)) {
            if (value instanceof Texture) dispose(value);
          }
          dispose(material);
        }
      });
      scene.clear();
      renderer.dispose();
      if (!renderer.getContext().isContextLost()) renderer.forceContextLoss();
      renderer.domElement.remove();
    };
  }, []);

  return <div ref={containerRef} className={styles.container} role="region" aria-label={t('viewer.canvas')}>
    {failed && <p role="alert" className={styles.error}>{t('viewer.webglError')}</p>}
  </div>;
}
