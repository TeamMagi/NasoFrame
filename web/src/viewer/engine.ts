import {
  ACESFilmicToneMapping, FrontSide, Material, MeshStandardMaterial,
  PMREMGenerator, SRGBColorSpace, Texture, Vector3, WebGLRenderer,
} from 'three';
import type { Mesh, WebGLRenderTarget } from 'three';
import { OrbitControls } from 'three/examples/jsm/controls/OrbitControls.js';
import { RoomEnvironment } from 'three/examples/jsm/environments/RoomEnvironment.js';
import type { ViewLabel } from '../contracts';
import type { LoadedModel } from './loadModel';
import { createScene } from './scene';
import { interpolatePose } from './transition';
import { cameraPose } from './views';
import type { CameraPose, ModelBounds } from './views';

export interface ViewerEngine {
  invalidate(): void;
  setModel(model: LoadedModel | null): void;
  setView(view: ViewLabel, options?: { animate?: boolean }): void;
  resetView(): void;
  dispose(): void;
}

export interface ViewerEngineOptions {
  onViewChange?: (view: ViewLabel | null) => void;
  onContextChange?: (available: boolean) => void;
}

interface Transition {
  from: CameraPose;
  to: CameraPose;
  start: number;
}

// GLTFLoader, materyal tanımı olmayan ilkelere bu isimsiz varsayılanı verir.
function isDefaultMaterial(material: Material): material is MeshStandardMaterial {
  return material instanceof MeshStandardMaterial
    && material.type === 'MeshStandardMaterial'
    && material.name === '' && Object.keys(material.userData).length === 0
    && material.color.getHex() === 0xffffff && material.emissive.getHex() === 0
    && material.metalness === 1 && material.roughness === 1
    && material.opacity === 1 && !material.transparent
    && material.depthTest && material.side === FrontSide
    && !material.vertexColors
    && !Object.values(material).some((value) => value instanceof Texture);
}

export function createViewerEngine(container: HTMLElement, options: ViewerEngineOptions = {}): ViewerEngine {
  const renderer = new WebGLRenderer({ antialias: true });
  const { scene, camera } = createScene();
  let controls: OrbitControls | undefined;
  let observer: ResizeObserver | undefined;
  let environment: WebGLRenderTarget | undefined;
  let model: LoadedModel | null = null;
  let bounds: ModelBounds = { center: [0, 0, 0], radius: 0.1 };
  let currentView: ViewLabel | null = 'front';
  let hadModel = false;
  let disposed = false;
  let available = true;
  let updatingControls = false;
  let frame: number | null = null;
  let transition: Transition | null = null;
  let lastWidth = 0;
  let lastHeight = 0;
  let lastDpr = 0;
  const originals = new Map<Mesh, Material | Material[]>();
  const replacements = new Map<Material, MeshStandardMaterial>();

  function invalidate() {
    if (!disposed && available && frame === null) frame = requestAnimationFrame(draw);
  }

  function stop() {
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
  }

  function updateControls() {
    updatingControls = true;
    try {
      return controls?.update() ?? false;
    } finally {
      updatingControls = false;
    }
  }

  function clearDamping() {
    if (!controls) return;
    const pose = readPose();
    controls.enableDamping = false;
    updateControls();
    controls.enableDamping = true;
    // Birikmiş hareketi temizlerken ekrandaki kamerayı sıçratmayız.
    applyPose(pose);
    updateControls();
  }

  function readPose(): CameraPose {
    return {
      position: [camera.position.x, camera.position.y, camera.position.z],
      target: controls ? [controls.target.x, controls.target.y, controls.target.z] : [0, 0, 0],
      up: [camera.up.x, camera.up.y, camera.up.z],
    };
  }

  function applyPose(pose: CameraPose) {
    camera.position.set(...pose.position);
    camera.up.set(...pose.up);
    controls?.target.set(...pose.target);
    camera.lookAt(...pose.target);
  }

  function draw(now: number) {
    frame = null;
    if (disposed || !available) return;
    const active = transition;
    if (active) {
      const t = Math.min(1, Math.max(0, (now - active.start) / 350));
      applyPose(interpolatePose(active.from, active.to, t));
      if (t === 1) transition = null;
    }
    const moving = updateControls();
    renderer.render(scene, camera);
    if (transition || (!active && moving)) invalidate();
  }

  function updateLimits() {
    if (!controls) return;
    const radius = Math.max(bounds.radius, 1e-6);
    const fit = cameraPose('front', bounds, camera.aspect);
    const fitDistance = Math.hypot(
      fit.position[0] - fit.target[0], fit.position[1] - fit.target[1], fit.position[2] - fit.target[2],
    );
    controls.minDistance = radius * 1.05;
    controls.maxDistance = Math.max(radius * 30, fitDistance * 4);
    camera.near = radius / 100;
    camera.far = controls.maxDistance + radius * 2;
    camera.updateProjectionMatrix();
  }

  function setView(view: ViewLabel, settings?: { animate?: boolean }) {
    if (disposed) return;
    clearDamping();
    currentView = view;
    const to = cameraPose(view, bounds, camera.aspect);
    const reducedMotion = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false;
    if (settings?.animate === false || reducedMotion || !available) {
      transition = null;
      applyPose(to);
      updateControls();
    } else {
      transition = { from: readPose(), to, start: performance.now() };
    }
    options.onViewChange?.(view);
    invalidate();
  }

  function restoreMaterials() {
    for (const [mesh, material] of originals) mesh.material = material;
    originals.clear();
    for (const material of replacements.values()) material.dispose();
    replacements.clear();
  }

  function skinMaterial(material: Material): Material {
    if (!isDefaultMaterial(material)) return material;
    let replacement = replacements.get(material);
    if (!replacement) {
      replacement = new MeshStandardMaterial({ color: 0xcda894, roughness: 0.72, metalness: 0 });
      replacement.flatShading = material.flatShading;
      replacements.set(material, replacement);
    }
    return replacement;
  }

  function setModel(next: LoadedModel | null) {
    if (disposed) return;
    transition = null;
    clearDamping();
    if (model) scene.remove(model.root);
    restoreMaterials();
    model = next;
    if (model) {
      bounds = model.bounds;
      for (const mesh of model.meshes) {
        const original = mesh.material;
        const material = Array.isArray(original) ? original.map(skinMaterial) : skinMaterial(original);
        if (Array.isArray(original)
          ? Array.isArray(material) && original.some((entry, i) => entry !== material[i])
          : material !== original) {
          originals.set(mesh, original);
          mesh.material = material;
        }
      }
      scene.add(model.root);
      updateLimits();
      if (!hadModel) {
        hadModel = true;
        setView('front', { animate: false });
      } else if (currentView) {
        setView(currentView, { animate: false });
      } else {
        const pose = cameraPose('front', bounds, camera.aspect);
        const distance = new Vector3(...pose.position).distanceTo(new Vector3(...pose.target));
        const offset = camera.position.clone().sub(controls?.target ?? new Vector3()).normalize();
        camera.position.set(...bounds.center).addScaledVector(offset, distance);
        controls?.target.set(...bounds.center);
        updateControls();
      }
    }
    invalidate();
  }

  function resize(force = false) {
    if (disposed || !available) return;
    const rect = container.getBoundingClientRect();
    const width = Math.max(rect.width, 1);
    const height = Math.max(rect.height, 1);
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    if (!force && width === lastWidth && height === lastHeight && dpr === lastDpr) return;
    lastWidth = width;
    lastHeight = height;
    lastDpr = dpr;
    camera.aspect = width / height;
    renderer.setPixelRatio(dpr);
    renderer.setSize(width, height);
    updateLimits();
    if (currentView) {
      transition = null;
      clearDamping();
      applyPose(cameraPose(currentView, bounds, camera.aspect));
      updateControls();
    }
    invalidate();
  }

  function onStart() {
    if (!transition) return;
    transition = null;
    if (currentView !== null) {
      currentView = null;
      options.onViewChange?.(null);
    }
  }

  function onChange() {
    if (updatingControls || disposed) return;
    transition = null;
    if (currentView !== null) {
      currentView = null;
      options.onViewChange?.(null);
    }
    invalidate();
  }

  function onContextLost(event: Event) {
    event.preventDefault();
    available = false;
    transition = null;
    stop();
    if (controls) controls.enabled = false;
    renderer.domElement.hidden = true;
    // Genel canvas kuralı hidden özelliğini geçersiz kılabilir.
    renderer.domElement.style.display = 'none';
    options.onContextChange?.(false);
  }

  function onContextRestored() {
    if (disposed) return;
    // PMREM sonucu GPU'da üretilir; kaybolan bağlamda tekrar hesaplanmalıdır.
    try {
      createEnvironment();
    } catch {
      options.onContextChange?.(false);
      return;
    }
    available = true;
    if (controls) controls.enabled = true;
    renderer.domElement.hidden = false;
    renderer.domElement.style.removeProperty('display');
    resize(true);
    options.onContextChange?.(true);
  }

  function createEnvironment() {
    const generator = new PMREMGenerator(renderer);
    let room: RoomEnvironment | undefined;
    try {
      room = new RoomEnvironment();
      const next = generator.fromScene(room);
      environment?.texture.dispose();
      environment?.dispose();
      environment = next;
      scene.environment = next.texture;
    } finally {
      room?.dispose();
      generator.dispose();
    }
  }

  function dispose() {
    if (disposed) return;
    disposed = true;
    transition = null;
    stop();
    observer?.disconnect();
    controls?.removeEventListener('start', onStart);
    controls?.removeEventListener('change', onChange);
    controls?.removeEventListener('end', invalidate);
    controls?.dispose();
    renderer.domElement.removeEventListener('webglcontextlost', onContextLost);
    renderer.domElement.removeEventListener('webglcontextrestored', onContextRestored);
    if (model) scene.remove(model.root);
    model = null;
    restoreMaterials();
    scene.environment = null;
    environment?.texture.dispose();
    environment?.dispose();
    scene.clear();
    renderer.dispose();
    if (!renderer.getContext().isContextLost()) renderer.forceContextLoss();
    renderer.domElement.remove();
  }

  try {
    renderer.outputColorSpace = SRGBColorSpace;
    renderer.toneMapping = ACESFilmicToneMapping;
    createEnvironment();
    container.appendChild(renderer.domElement);
    controls = new OrbitControls(camera, renderer.domElement);
    controls.enableDamping = true;
    controls.dampingFactor = 0.1;
    controls.enablePan = false;
    controls.minPolarAngle = 0.01;
    // Bazal −65° için gereken 155° kutup açısı serbesttir.
    controls.maxPolarAngle = Math.PI - 0.01;
    controls.addEventListener('start', onStart);
    controls.addEventListener('change', onChange);
    controls.addEventListener('end', invalidate);
    renderer.domElement.addEventListener('webglcontextlost', onContextLost);
    renderer.domElement.addEventListener('webglcontextrestored', onContextRestored);
    observer = new ResizeObserver(() => resize());
    observer.observe(container);
    resize();
  } catch (error: unknown) {
    dispose();
    throw error;
  }

  return { invalidate, setModel, setView, resetView: () => setView('front'), dispose };
}
