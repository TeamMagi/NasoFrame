import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import rig from '../../fixtures/synthetic-head/head.rig.json';
import { isRecord } from '../contracts/examples';
import { isRig } from '../contracts/rig';
import { loadModel } from '../viewer/loadModel';
import { modelGeometry } from './modelGeometry';
import { loadNose } from './session';
import { useNoseEditor } from './useNoseEditor';

function isFileReader(value: unknown): value is { readFileSync(path: URL): Uint8Array } {
  return isRecord(value) && typeof value.readFileSync === 'function';
}
const fsName: string = 'node:fs';
const fs: unknown = await import(fsName);
if (!isFileReader(fs)) throw new Error('Node dosya sistemi bulunamadı.');
const read = (path: string) => new Uint8Array(fs.readFileSync(new URL(path, import.meta.url)));
const bytes = (values: Float32Array) => new Uint8Array(values.buffer, values.byteOffset, values.byteLength);

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

it('gerçek WASM ile uç çıkıklığını mm olarak uygular, normalleri günceller ve baytları geri getirir', async () => {
  if (!isRig(rig)) throw new Error('Fikstür rig geçersiz.');
  await loadNose(read('./pkg/naso_nose_bg.wasm'));
  const model = await loadModel(read('../../fixtures/synthetic-head/head.glb').buffer);
  const base = modelGeometry(model);
  const frames = new Map<number, FrameRequestCallback>();
  let nextFrame = 0;
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
    const id = ++nextFrame; frames.set(id, callback); return id;
  });
  vi.stubGlobal('cancelAnimationFrame', (id: number) => { frames.delete(id); });
  const onFrame = vi.fn();
  const props = { model, rig, glbToRig: Uint32Array.from({ length: model.vertexCount }, (_, i) => i),
    rigVertexCount: model.vertexCount, onFrame };
  const hook = renderHook(useNoseEditor, { initialProps: props });
  function step() {
    act(() => {
      const callbacks = [...frames.values()]; frames.clear();
      for (const callback of callbacks) callback(16);
    });
  }
  try {
    await waitFor(() => expect(hook.result.current.state.status).toBe('ready'));
    const tool = rig.tools.find((candidate) => candidate.name === 'tip_projection');
    if (!tool) throw new Error('Uç çıkıklığı aracı eksik.');
    const control = tool.vertices[tool.weights.indexOf(1)];
    if (control === undefined) throw new Error('Kontrol köşesi eksik.');
    act(() => hook.result.current.setEdits([{ tool: tool.name, value: tool.max }])); step();
    expect(hook.result.current.lastError).toBeNull();
    const deformed = modelGeometry(model);
    expect((deformed.basePositions[control * 3 + 2]! - base.basePositions[control * 3 + 2]!) * 1000).toBeCloseTo(tool.max, 2);
    expect(bytes(deformed.baseNormals)).not.toEqual(bytes(base.baseNormals));
    for (let i = 0; i < deformed.baseNormals.length; i += 3) {
      const length = Math.hypot(deformed.baseNormals[i]!, deformed.baseNormals[i + 1]!, deformed.baseNormals[i + 2]!);
      expect(Number.isFinite(length)).toBe(true);
      expect(length).toBeCloseTo(1, 5);
    }
    act(() => hook.result.current.setEdits([{ tool: tool.name, value: 0 }])); step();
    const restored = modelGeometry(model);
    expect(bytes(restored.basePositions)).toEqual(bytes(base.basePositions));
    expect(bytes(restored.baseNormals)).toEqual(bytes(base.baseNormals));
    expect(onFrame).toHaveBeenCalledTimes(2);
  } finally { hook.unmount(); model.dispose(); }
});
