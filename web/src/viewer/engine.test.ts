import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Mock } from 'vitest';
import { createElement, createRef, StrictMode } from 'react';
import { act, cleanup, render, screen } from '@testing-library/react';
import { Mesh, MeshStandardMaterial, Object3D, SphereGeometry, Vector3 } from 'three';
import type { PerspectiveCamera, Scene, Texture } from 'three';
import { createViewerEngine } from './engine';
import type { ViewerEngine, ViewerEngineOptions } from './engine';
import type { LoadedModel } from './loadModel';
import { cameraPose } from './views';
import { ViewerCanvas } from './ViewerCanvas';
import type { ViewerHandle } from './ViewerCanvas';
import { i18n, initI18n } from '../i18n';

interface RendererMock {
  domElement: HTMLCanvasElement;
  render: Mock<(scene: Scene, camera: PerspectiveCamera) => void>;
  setSize: Mock<(width: number, height: number) => void>;
  setPixelRatio: Mock<(ratio: number) => void>;
  dispose: Mock<() => void>;
  forceContextLoss: Mock<() => void>;
}

interface ControlsMock {
  object: PerspectiveCamera;
  target: Vector3;
  enableDamping: boolean;
  enablePan: boolean;
  enabled: boolean;
  minDistance: number;
  maxDistance: number;
  minPolarAngle: number;
  maxPolarAngle: number;
  remainingUpdates: number;
  update: Mock<() => boolean>;
  dispose: Mock<() => void>;
  dispatchEvent(event: { type: string }): void;
}

const fakes = vi.hoisted(() => ({
  renderers: new Array<RendererMock>(),
  controls: new Array<ControlsMock>(),
  targets: new Array<{ texture: Texture; dispose: Mock<() => void> }>(),
  generators: new Array<{ dispose: Mock<() => void> }>(),
  rooms: new Array<{ dispose: Mock<() => void> }>(),
  observers: new Array<{ resize(): void; disconnect: Mock<() => void> }>(),
  failEnvironment: false,
  failRenderer: false,
}));

vi.mock('three', async (importOriginal) => {
  const actual = await importOriginal<typeof import('three')>();
  return {
    ...actual,
    WebGLRenderer: class {
      domElement = document.createElement('canvas');
      render = vi.fn<(scene: Scene, camera: PerspectiveCamera) => void>();
      dispose = vi.fn<() => void>();
      forceContextLoss = vi.fn<() => void>();
      setSize = vi.fn<(width: number, height: number) => void>();
      setPixelRatio = vi.fn<(ratio: number) => void>();
      getContext = () => ({ isContextLost: () => false });
      constructor() {
        if (fakes.failRenderer) throw new Error('Sentetik WebGL hatası');
        fakes.renderers.push(this);
      }
    },
    PMREMGenerator: class {
      dispose = vi.fn<() => void>();
      fromScene = vi.fn(() => {
        if (fakes.failEnvironment) throw new Error('Sentetik ortam hatası');
        const texture = new actual.Texture();
        vi.spyOn(texture, 'dispose');
        const target = { texture, dispose: vi.fn<() => void>() };
        fakes.targets.push(target);
        return target;
      });
      constructor() { fakes.generators.push(this); }
    },
  };
});

vi.mock('three/examples/jsm/controls/OrbitControls.js', async () => {
  const { Vector3 } = await import('three');
  return {
    OrbitControls: class {
      target = new Vector3();
      enableDamping = false;
      enablePan = true;
      enabled = true;
      minDistance = 0;
      maxDistance = Infinity;
      minPolarAngle = 0;
      maxPolarAngle = Math.PI;
      remainingUpdates = 0;
      listeners = new Map<string, Set<() => void>>();
      dispose = vi.fn<() => void>();
      update = vi.fn(() => {
        if (!this.enableDamping) this.remainingUpdates = 0;
        if (this.remainingUpdates <= 0) return false;
        this.remainingUpdates--;
        this.dispatchEvent({ type: 'change' });
        return true;
      });
      constructor(public object: PerspectiveCamera) { fakes.controls.push(this); }
      addEventListener(type: string, listener: () => void) {
        let listeners = this.listeners.get(type);
        if (!listeners) {
          listeners = new Set();
          this.listeners.set(type, listeners);
        }
        listeners.add(listener);
      }
      removeEventListener(type: string, listener: () => void) { this.listeners.get(type)?.delete(listener); }
      dispatchEvent(event: { type: string }) {
        for (const listener of this.listeners.get(event.type) ?? []) listener();
      }
    },
  };
});

vi.mock('three/examples/jsm/environments/RoomEnvironment.js', async () => {
  const { Scene } = await import('three');
  return {
    RoomEnvironment: class extends Scene {
      dispose = vi.fn<() => void>();
      constructor() { super(); fakes.rooms.push(this); }
    },
  };
});

let now = 0;
let nextFrame = 0;
const frames = new Map<number, FrameRequestCallback>();
const engines: ViewerEngine[] = [];

function step(time: number) {
  now = time;
  const callbacks = [...frames.values()];
  frames.clear();
  for (const callback of callbacks) callback(time);
}

function setup(options?: ViewerEngineOptions) {
  const container = document.createElement('div');
  let width = 800;
  let height = 600;
  vi.spyOn(container, 'getBoundingClientRect').mockImplementation(() => new DOMRect(0, 0, width, height));
  const engine = createViewerEngine(container, options);
  engines.push(engine);
  const renderer = fakes.renderers.at(-1);
  const controls = fakes.controls.at(-1);
  const observer = fakes.observers.at(-1);
  if (!renderer || !controls || !observer) throw new Error('Sahte motor kurulamadı');
  return {
    engine, container, renderer, controls, observer,
    resize: (w: number, h: number) => { width = w; height = h; observer.resize(); },
  };
}

function syntheticModel(): LoadedModel {
  const root = new Object3D();
  const material = new MeshStandardMaterial({ metalness: 1, roughness: 1 });
  const geometry = new SphereGeometry(0.1, 8, 6);
  vi.spyOn(material, 'dispose');
  vi.spyOn(geometry, 'dispose');
  const mesh = new Mesh(geometry, material);
  root.add(mesh);
  return {
    root, meshes: [mesh], vertexCount: geometry.getAttribute('position').count,
    bounds: { center: [0.02, 0.01, -0.03], radius: 0.1 }, dispose: vi.fn(),
  };
}

beforeEach(() => {
  now = 0;
  nextFrame = 0;
  frames.clear();
  for (const collection of [fakes.renderers, fakes.controls, fakes.targets, fakes.generators, fakes.rooms, fakes.observers]) collection.length = 0;
  fakes.failEnvironment = false;
  fakes.failRenderer = false;
  vi.spyOn(performance, 'now').mockImplementation(() => now);
  vi.stubGlobal('requestAnimationFrame', vi.fn((callback: FrameRequestCallback) => {
    const id = ++nextFrame;
    frames.set(id, callback);
    return id;
  }));
  vi.stubGlobal('cancelAnimationFrame', vi.fn((id: number) => { frames.delete(id); }));
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: false })));
  vi.stubGlobal('ResizeObserver', class implements ResizeObserver {
    disconnect = vi.fn<() => void>();
    observe = vi.fn();
    unobserve = vi.fn();
    constructor(callback: ResizeObserverCallback) {
      fakes.observers.push({ resize: () => callback([], this), disconnect: this.disconnect });
    }
  });
});

afterEach(() => {
  cleanup();
  for (const engine of engines.splice(0)) engine.dispose();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('React görüntüleyici bağlantısı', () => {
  it('StrictMode çift mount sonrasında tek tuval bırakır ve modeli bırakmaz', async () => {
    await initI18n();
    const model = syntheticModel();
    const { container, unmount } = render(createElement(StrictMode, null, createElement(ViewerCanvas, { model })));
    expect(fakes.renderers).toHaveLength(2);
    expect(fakes.renderers[0]?.dispose).toHaveBeenCalledTimes(1);
    expect(container.querySelectorAll('canvas')).toHaveLength(1);
    expect(model.dispose).not.toHaveBeenCalled();
    unmount();
    expect(fakes.renderers[1]?.dispose).toHaveBeenCalledTimes(1);
    expect(model.root.parent).toBeNull();
    expect(model.dispose).not.toHaveBeenCalled();
    expect(frames.size).toBe(0);
  });

  it('callback ve model değişiminde motoru korur; ref güncel callback ile çalışır', async () => {
    await initI18n();
    const firstCallback = vi.fn();
    const nextCallback = vi.fn();
    const ref = createRef<ViewerHandle>();
    const { rerender } = render(createElement(ViewerCanvas, { model: null, ref, onViewChange: firstCallback }));
    const model = syntheticModel();
    rerender(createElement(ViewerCanvas, { model, ref, onViewChange: nextCallback }));
    expect(fakes.renderers).toHaveLength(1);
    expect(model.root.parent).not.toBeNull();
    nextCallback.mockClear();
    act(() => ref.current?.setView('basal'));
    expect(nextCallback).toHaveBeenLastCalledWith('basal');
    expect(firstCallback).not.toHaveBeenCalled();
    act(() => { ref.current?.setView('front'); step(400); });
    expect(frames.size).toBe(0);
    act(() => { ref.current?.invalidate(); ref.current?.invalidate(); });
    expect(frames.size).toBe(1);
    act(() => ref.current?.resetView());
    expect(nextCallback).toHaveBeenLastCalledWith('front');
    rerender(createElement(ViewerCanvas, { model: null, ref, onViewChange: nextCallback }));
    expect(model.root.parent).toBeNull();
    expect(model.dispose).not.toHaveBeenCalled();
  });

  it('WebGL kurulamazsa mevcut çevrilmiş hata mesajını gösterir', async () => {
    await initI18n();
    fakes.failRenderer = true;
    render(createElement(ViewerCanvas, { model: null }));
    expect(screen.getByRole('alert')).toHaveTextContent(i18n.t('viewer.webglError'));
    expect(frames.size).toBe(0);
  });

  it('bağlam kaybında hata gösterir, bağlam geri geldiğinde kaldırır', async () => {
    await initI18n();
    render(createElement(ViewerCanvas, { model: null }));
    const renderer = fakes.renderers[0];
    if (!renderer) throw new Error('Sahte renderer eksik');
    act(() => { renderer.domElement.dispatchEvent(new Event('webglcontextlost', { cancelable: true })); });
    expect(screen.getByRole('alert')).toHaveTextContent(i18n.t('viewer.webglError'));
    act(() => { renderer.domElement.dispatchEvent(new Event('webglcontextrestored')); });
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
});

describe('Gerektiğinde çizim yapan motor', () => {
  it('invalidate tek kare ister; bağlam kaybında ve dispose sonrasında durur', () => {
    const { engine, renderer } = setup();
    step(0);
    engine.invalidate(); engine.invalidate();
    expect(frames.size).toBe(1);
    step(16);
    expect(renderer.render).toHaveBeenCalledTimes(2);
    expect(frames.size).toBe(0);
    renderer.domElement.dispatchEvent(new Event('webglcontextlost', { cancelable: true }));
    engine.invalidate();
    expect(frames.size).toBe(0);
    engine.dispose(); engine.invalidate();
    expect(frames.size).toBe(0);
  });
  it('ilk kareden sonra boşta durur ve aynı anda yalnız bir kare ister', () => {
    const { engine, renderer } = setup();
    expect(frames.size).toBe(1);
    step(0);
    expect(renderer.render).toHaveBeenCalledTimes(1);
    expect(frames.size).toBe(0);
    step(16);
    expect(renderer.render).toHaveBeenCalledTimes(1);
    engine.setView('left_profile', { animate: false });
    engine.setView('right_profile', { animate: false });
    expect(frames.size).toBe(1);
    step(32);
    expect(frames.size).toBe(0);
    engine.setModel(syntheticModel());
    expect(frames.size).toBe(1);
    step(48);
    expect(frames.size).toBe(0);
    engine.setModel(null);
    expect(frames.size).toBe(1);
  });

  it('görünüm geçişini yaklaşık 350 ms sürdürür ve sonunda durur', () => {
    const onViewChange = vi.fn();
    const { engine, controls, renderer } = setup({ onViewChange });
    const model = syntheticModel();
    engine.setModel(model);
    step(0);
    const from = controls.object.position.clone();
    engine.setView('left_profile');
    expect(onViewChange).toHaveBeenLastCalledWith('left_profile');
    step(175);
    const expected = cameraPose('left_profile', model.bounds, 800 / 600);
    expect(controls.object.position.distanceTo(from)).toBeGreaterThan(0.01);
    expect(controls.object.position.distanceTo(new Vector3(...expected.position))).toBeGreaterThan(0.01);
    expect(frames.size).toBe(1);
    step(350);
    expect(controls.object.position.toArray()).toEqual(expected.position);
    expect(frames.size).toBe(0);
    const count = renderer.render.mock.calls.length;
    step(1000);
    expect(renderer.render).toHaveBeenCalledTimes(count);
    expect(onViewChange).not.toHaveBeenCalledWith(null);
  });

  it('sönümleme bitene kadar çizer, sonrasında durur', () => {
    const { controls } = setup();
    step(0);
    controls.remainingUpdates = 3;
    controls.dispatchEvent({ type: 'change' });
    for (const time of [16, 32, 48]) {
      step(time);
      expect(frames.size).toBe(1);
    }
    step(64);
    expect(frames.size).toBe(0);
  });

  it('elle döndürmede geçişi iptal eder ve null değerini bir kez bildirir', () => {
    const onViewChange = vi.fn();
    const { engine, controls } = setup({ onViewChange });
    step(0);
    engine.setView('basal');
    step(100);
    controls.dispatchEvent({ type: 'start' });
    controls.object.position.set(0.4, 0.1, 0.5);
    controls.dispatchEvent({ type: 'change' });
    controls.dispatchEvent({ type: 'change' });
    controls.dispatchEvent({ type: 'end' });
    step(500);
    expect(controls.object.position.toArray()).toEqual([0.4, 0.1, 0.5]);
    expect(onViewChange.mock.calls.filter(([view]) => view === null)).toHaveLength(1);
    expect(frames.size).toBe(0);
    engine.resetView();
    controls.dispatchEvent({ type: 'start' });
    controls.dispatchEvent({ type: 'change' });
    expect(onViewChange.mock.calls.filter(([view]) => view === null)).toHaveLength(2);
  });

  it('geçişi sürüklemeden kesen tıklamada görünümü yalnız bir kez temizler', () => {
    const onViewChange = vi.fn();
    const { engine, controls, resize } = setup({ onViewChange });
    engine.setModel(syntheticModel());
    step(0);
    engine.setView('left_profile');
    step(175);
    const interrupted = controls.object.position.clone();
    onViewChange.mockClear();
    controls.dispatchEvent({ type: 'start' });
    controls.dispatchEvent({ type: 'end' });
    controls.dispatchEvent({ type: 'start' });
    controls.dispatchEvent({ type: 'end' });
    expect(onViewChange.mock.calls).toEqual([[null]]);
    step(500);
    expect(controls.object.position.toArray()).toEqual(interrupted.toArray());
    expect(frames.size).toBe(0);
    resize(300, 900);
    expect(controls.object.position.toArray()).toEqual(interrupted.toArray());
    controls.dispatchEvent({ type: 'change' });
    expect(onViewChange.mock.calls).toEqual([[null]]);
  });

  it('geçiş yokken yalnız tıklamayla seçili görünümü değiştirmez', () => {
    const onViewChange = vi.fn();
    const { engine, controls, resize } = setup({ onViewChange });
    const model = syntheticModel();
    engine.setModel(model);
    engine.setView('left_profile', { animate: false });
    step(0);
    onViewChange.mockClear();
    const before = controls.object.position.clone();
    controls.dispatchEvent({ type: 'start' });
    controls.dispatchEvent({ type: 'end' });
    step(16);
    expect(onViewChange).not.toHaveBeenCalled();
    expect(controls.object.position.toArray()).toEqual(before.toArray());
    resize(300, 900);
    expect(controls.object.position.toArray()).toEqual(cameraPose('left_profile', model.bounds, 1 / 3).position);
    expect(onViewChange).not.toHaveBeenCalled();
  });

  it('aynı boyut ve DPR ile ilk gözlemci bildirimi geçişi kesmez', () => {
    const { engine, container, controls, renderer, observer } = setup();
    const model = syntheticModel();
    engine.setModel(model);
    engine.setView('left_profile');
    const before = controls.object.position.clone();
    const projection = vi.spyOn(controls.object, 'updateProjectionMatrix');
    renderer.setSize.mockClear();
    renderer.setPixelRatio.mockClear();
    controls.update.mockClear();
    observer.resize();
    expect(container.getBoundingClientRect).toHaveBeenCalledTimes(2);
    expect(renderer.setSize).not.toHaveBeenCalled();
    expect(renderer.setPixelRatio).not.toHaveBeenCalled();
    expect(projection).not.toHaveBeenCalled();
    expect(controls.update).not.toHaveBeenCalled();
    expect(controls.object.position.toArray()).toEqual(before.toArray());
    step(175);
    const expected = cameraPose('left_profile', model.bounds, 800 / 600);
    expect(controls.object.position.distanceTo(before)).toBeGreaterThan(0.01);
    expect(controls.object.position.distanceTo(new Vector3(...expected.position))).toBeGreaterThan(0.01);
    expect(frames.size).toBe(1);
    step(350);
    expect(controls.object.position.toArray()).toEqual(expected.position);
    expect(frames.size).toBe(0);
    observer.resize();
    expect(frames.size).toBe(0);
  });

  it('yalnız DPR değişince de boyutlandırır ve DPR değerini ikiyle sınırlar', () => {
    vi.stubGlobal('devicePixelRatio', 1);
    const { renderer, observer } = setup();
    step(0);
    renderer.setSize.mockClear();
    renderer.setPixelRatio.mockClear();
    vi.stubGlobal('devicePixelRatio', 3);
    observer.resize();
    expect(renderer.setPixelRatio.mock.calls).toEqual([[2]]);
    expect(renderer.setSize.mock.calls).toEqual([[800, 600]]);
    step(16);
    vi.stubGlobal('devicePixelRatio', 4);
    observer.resize();
    expect(renderer.setSize).toHaveBeenCalledTimes(1);
    expect(renderer.setPixelRatio).toHaveBeenCalledTimes(1);
    expect(frames.size).toBe(0);
  });

  it('azaltılmış hareket tercihinde animasyonsuz yerleşir', () => {
    vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: true })));
    const { engine, controls } = setup();
    const model = syntheticModel();
    engine.setModel(model);
    step(0);
    engine.setView('basal');
    expect(controls.object.position.toArray()).toEqual(cameraPose('basal', model.bounds, 800 / 600).position);
    step(16);
    expect(frames.size).toBe(0);
  });

  it('ilk modeli önden sığdırır; boyut değişince seçili görünümü yeniden sığdırır', () => {
    const { engine, controls, resize } = setup();
    const model = syntheticModel();
    engine.setView('basal', { animate: false });
    engine.setModel(model);
    expect(controls.object.position.toArray()).toEqual(cameraPose('front', model.bounds, 800 / 600).position);
    engine.setView('left_oblique', { animate: false });
    resize(300, 900);
    expect(controls.object.position.toArray()).toEqual(cameraPose('left_oblique', model.bounds, 1 / 3).position);
    expect(controls.minDistance).toBeGreaterThan(model.bounds.radius);
    expect(controls.maxDistance).toBeGreaterThan(controls.object.position.distanceTo(controls.target));
    expect(controls.maxPolarAngle).toBeGreaterThan(155 * Math.PI / 180);
    expect(controls.enableDamping).toBe(true);
    expect(controls.enablePan).toBe(false);
    controls.dispatchEvent({ type: 'change' });
    const manual = controls.object.position.clone();
    resize(1200, 400);
    expect(controls.object.position.toArray()).toEqual(manual.toArray());
  });

  it('eski modeli bırakmaz; varsayılan materyali geri getirir ve motor materyalini bırakır', () => {
    const { engine } = setup();
    const first = syntheticModel();
    const second = syntheticModel();
    const mesh = first.meshes[0];
    if (!mesh) throw new Error('Sentetik mesh eksik');
    const original = mesh.material;
    engine.setModel(first);
    const replacement = mesh.material;
    expect(replacement).not.toBe(original);
    if (!(replacement instanceof MeshStandardMaterial)) throw new Error('Cilt materyali eksik');
    const disposeSkin = vi.spyOn(replacement, 'dispose');
    engine.setModel(second);
    expect(first.root.parent).toBeNull();
    expect(mesh.material).toBe(original);
    expect(first.dispose).not.toHaveBeenCalled();
    expect(mesh.geometry.dispose).not.toHaveBeenCalled();
    if (Array.isArray(original)) throw new Error('Beklenmeyen çoklu materyal');
    expect(original.dispose).not.toHaveBeenCalled();
    expect(disposeSkin).toHaveBeenCalledTimes(1);
    engine.dispose();
    expect(second.dispose).not.toHaveBeenCalled();
  });

  it('modelin kendi materyalini ve çoklu materyal dizisini korur', () => {
    const { engine } = setup();
    const model = syntheticModel();
    const mesh = model.meshes[0];
    if (!mesh) throw new Error('Sentetik mesh eksik');
    const own = new MeshStandardMaterial({ color: 0x883322 });
    const original = [own, new MeshStandardMaterial({ metalness: 1 })];
    mesh.material = original;
    engine.setModel(model);
    expect(Array.isArray(mesh.material) && mesh.material[0]).toBe(own);
    expect(mesh.material).not.toBe(original);
    engine.setModel(null);
    expect(mesh.material).toBe(original);
  });

  it('bağlam kaybında durur, tuvali gizler ve geri gelince tekrar çizer', () => {
    const onContextChange = vi.fn();
    const { engine, renderer, controls } = setup({ onContextChange });
    const event = new Event('webglcontextlost', { cancelable: true });
    renderer.domElement.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    expect(frames.size).toBe(0);
    expect(renderer.domElement.hidden).toBe(true);
    expect(renderer.domElement.style.display).toBe('none');
    expect(controls.enabled).toBe(false);
    expect(onContextChange).toHaveBeenLastCalledWith(false);
    engine.setView('basal');
    expect(frames.size).toBe(0);
    renderer.domElement.dispatchEvent(new Event('webglcontextrestored'));
    expect(fakes.targets).toHaveLength(2);
    expect(fakes.targets[0]?.texture.dispose).toHaveBeenCalledTimes(1);
    expect(fakes.targets[0]?.dispose).toHaveBeenCalledTimes(1);
    expect(renderer.domElement.hidden).toBe(false);
    expect(renderer.domElement.style.display).toBe('');
    expect(controls.enabled).toBe(true);
    expect(onContextChange).toHaveBeenLastCalledWith(true);
    expect(frames.size).toBe(1);
    step(16);
    expect(frames.size).toBe(0);
  });

  it('bağlam yokken boyutlandırmayı atlar ve model değişiminde son geçerli oranı korur', () => {
    const { engine, renderer, controls, container, resize } = setup();
    engine.setModel(syntheticModel());
    controls.object.position.set(0.4, 0.2, -0.3);
    controls.dispatchEvent({ type: 'change' });
    step(0);
    renderer.domElement.dispatchEvent(new Event('webglcontextlost', { cancelable: true }));
    renderer.setSize.mockClear();
    renderer.setPixelRatio.mockClear();
    controls.update.mockClear();
    const projection = vi.spyOn(controls.object, 'updateProjectionMatrix');
    vi.mocked(container.getBoundingClientRect).mockClear();
    const before = controls.object.position.clone();
    resize(0, 0);
    expect(container.getBoundingClientRect).not.toHaveBeenCalled();
    expect(renderer.setSize).not.toHaveBeenCalled();
    expect(renderer.setPixelRatio).not.toHaveBeenCalled();
    expect(projection).not.toHaveBeenCalled();
    expect(controls.update).not.toHaveBeenCalled();
    expect(controls.object.aspect).toBe(800 / 600);
    expect(controls.object.position.toArray()).toEqual(before.toArray());
    expect(frames.size).toBe(0);
    const next = syntheticModel();
    engine.setModel(next);
    const expected = cameraPose('front', next.bounds, 800 / 600);
    const expectedDistance = new Vector3(...expected.position).distanceTo(new Vector3(...expected.target));
    expect(controls.object.position.distanceTo(controls.target)).toBeCloseTo(expectedDistance, 12);
    const manual = controls.object.position.clone();
    resize(600, 300);
    renderer.domElement.dispatchEvent(new Event('webglcontextrestored'));
    expect(renderer.setSize.mock.calls).toEqual([[600, 300]]);
    expect(controls.object.aspect).toBe(2);
    expect(controls.object.position.toArray()).toEqual(manual.toArray());
    expect(frames.size).toBe(1);
  });

  it('bağlam geri geldiğinde boyut ve DPR aynı olsa da boyutlandırmayı zorlar', () => {
    const { renderer, controls, observer } = setup();
    step(0);
    renderer.domElement.dispatchEvent(new Event('webglcontextlost', { cancelable: true }));
    renderer.setSize.mockClear();
    renderer.setPixelRatio.mockClear();
    const projection = vi.spyOn(controls.object, 'updateProjectionMatrix');
    renderer.domElement.dispatchEvent(new Event('webglcontextrestored'));
    expect(renderer.setSize.mock.calls).toEqual([[800, 600]]);
    expect(renderer.setPixelRatio).toHaveBeenCalledTimes(1);
    expect(projection).toHaveBeenCalledTimes(1);
    expect(frames.size).toBe(1);
    step(16);
    observer.resize();
    expect(renderer.setSize).toHaveBeenCalledTimes(1);
    expect(frames.size).toBe(0);
  });

  it('dispose iki kez güvenlidir; kareleri, gözlemciyi ve kaynakları bırakır', () => {
    const onViewChange = vi.fn();
    const onContextChange = vi.fn();
    const { engine, renderer, container, controls, observer } = setup({ onViewChange, onContextChange });
    const model = syntheticModel();
    engine.setModel(model);
    engine.setView('basal');
    engine.dispose();
    engine.dispose();
    expect(frames.size).toBe(0);
    expect(container.children).toHaveLength(0);
    expect(model.root.parent).toBeNull();
    expect(model.dispose).not.toHaveBeenCalled();
    expect(observer.disconnect).toHaveBeenCalledTimes(1);
    expect(controls.dispose).toHaveBeenCalledTimes(1);
    expect(renderer.dispose).toHaveBeenCalledTimes(1);
    expect(renderer.forceContextLoss).toHaveBeenCalledTimes(1);
    expect(fakes.targets[0]?.texture.dispose).toHaveBeenCalledTimes(1);
    expect(fakes.targets[0]?.dispose).toHaveBeenCalledTimes(1);
    expect(fakes.generators[0]?.dispose).toHaveBeenCalledTimes(1);
    expect(fakes.rooms[0]?.dispose).toHaveBeenCalledTimes(1);
    onViewChange.mockClear();
    onContextChange.mockClear();
    controls.dispatchEvent({ type: 'change' });
    renderer.domElement.dispatchEvent(new Event('webglcontextrestored'));
    observer.resize();
    engine.setModel(null);
    engine.resetView();
    expect(onViewChange).not.toHaveBeenCalled();
    expect(onContextChange).not.toHaveBeenCalled();
    expect(frames.size).toBe(0);
  });

  it('kurulum yarıda hata verirse oluşturulmuş kaynakları bırakır', () => {
    fakes.failEnvironment = true;
    expect(() => createViewerEngine(document.createElement('div'))).toThrow('Sentetik ortam hatası');
    expect(fakes.renderers[0]?.dispose).toHaveBeenCalledTimes(1);
    expect(fakes.generators[0]?.dispose).toHaveBeenCalledTimes(1);
    expect(fakes.rooms[0]?.dispose).toHaveBeenCalledTimes(1);
    expect(frames.size).toBe(0);
  });
});
