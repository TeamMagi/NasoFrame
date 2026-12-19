import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { BufferAttribute, BufferGeometry, Mesh, Object3D } from 'three';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import rig from '../../fixtures/synthetic-head/head.rig.json';
import type { LoadedModel } from '../viewer/loadModel';
import { createNoseSession, NoseError } from './session';
import type { NoseSession } from './session';
import { useNoseEditor } from './useNoseEditor';

vi.mock('./session', async (original) => ({ ...await original<typeof import('./session')>(), createNoseSession: vi.fn() }));
type Input = Parameters<typeof useNoseEditor>[0];
const frames = new Map<number, FrameRequestCallback>();
let nextFrame = 0;
const sessions: NoseSession[] = [];

function model(): LoadedModel {
  const geometry = new BufferGeometry();
  geometry.setAttribute('position', new BufferAttribute(new Float32Array([0, -0, 0, 1, 0, 0, 0, 1, 0]), 3));
  geometry.setAttribute('normal', new BufferAttribute(new Float32Array([-0, 0, 1, 0.6, 0, 0.8, 0, 0.6, 0.8]), 3));
  geometry.setIndex([0, 1, 2]);
  const mesh = new Mesh(geometry), root = new Object3D(); root.add(mesh);
  return { root, meshes: [mesh], vertexCount: 3, bounds: { center: [0, 0, 0], radius: 1 }, dispose: vi.fn() };
}
function input(): Input {
  return { model: model(), rig, glbToRig: new Uint32Array([0, 1, 2]), rigVertexCount: 3, onFrame: vi.fn() };
}
function snapshot(loaded: LoadedModel | null) {
  if (!loaded) throw new Error('Model eksik.');
  return loaded.meshes.flatMap((mesh) => ['position', 'normal'].map((name) => {
    const values = mesh.geometry.getAttribute(name).array;
    return Uint8Array.from(new Uint8Array(values.buffer, values.byteOffset, values.byteLength));
  }));
}
function step() {
  act(() => {
    const callbacks = [...frames.values()]; frames.clear();
    for (const callback of callbacks) callback(16);
  });
}
async function setup(props = input()) {
  const hook = renderHook(useNoseEditor, { initialProps: props });
  await waitFor(() => expect(hook.result.current.state.status).toBe('ready'));
  return { ...hook, props };
}

beforeEach(() => {
  frames.clear(); sessions.length = 0; nextFrame = 0;
  vi.stubGlobal('requestAnimationFrame', vi.fn((callback: FrameRequestCallback) => {
    const id = ++nextFrame; frames.set(id, callback); return id;
  }));
  vi.stubGlobal('cancelAnimationFrame', vi.fn((id: number) => { frames.delete(id); }));
  vi.mocked(createNoseSession).mockReset().mockImplementation(async ({ glbPositions }) => {
    const session = {
      affected: new Uint32Array([0]),
      deform: vi.fn<NoseSession['deform']>((edits) => {
        const result = new Float32Array(glbPositions.subarray(0, 3));
        result[2] = (edits[0]?.value ?? 0) / 10;
        return result;
      }),
      dispose: vi.fn(),
    };
    sessions.push(session);
    return session;
  });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('canlı burun düzenleyicisi', () => {
  it('aynı karedeki çağrıları son düzenlemeye birleştirir ve taban kopyasını WASM’a verir', async () => {
    const hook = await setup();
    const edits = [{ tool: 'tip_projection', value: 3 }];
    act(() => {
      hook.result.current.setEdits([{ tool: 'tip_projection', value: 1 }]);
      hook.result.current.setEdits([{ tool: 'tip_projection', value: 2 }]);
      hook.result.current.setEdits(edits);
      edits[0]!.value = 4;
    });
    expect(frames.size).toBe(1);
    expect(sessions[0]!.deform).not.toHaveBeenCalled();
    step();
    expect(sessions[0]!.deform).toHaveBeenCalledExactlyOnceWith([{ tool: 'tip_projection', value: 3 }]);
    expect(hook.props.onFrame).toHaveBeenCalledOnce();
    const positions = hook.props.model!.meshes[0]!.geometry.getAttribute('position').array;
    const base = vi.mocked(createNoseSession).mock.calls[0]![0].glbPositions;
    expect(positions[2]).toBeCloseTo(0.3);
    expect(base[2]).toBe(0);
    expect(base).not.toBe(positions);
  });

  it.each([{ reset: [] }, { reset: [{ tool: 'tip_projection', value: 0 }] }])('sıfırlamada konum ve normal baytlarını birebir geri getirir', async ({ reset }) => {
    const hook = await setup();
    const original = snapshot(hook.props.model);
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 3 }])); step();
    expect(snapshot(hook.props.model)[0]).not.toEqual(original[0]);
    expect(snapshot(hook.props.model)[1]).not.toEqual(original[1]);
    act(() => hook.result.current.setEdits(reset)); step();
    expect(snapshot(hook.props.model)).toEqual(original);
    expect(sessions[0]!.deform).toHaveBeenCalledOnce();
    expect(hook.props.onFrame).toHaveBeenCalledTimes(2);
  });

  it('unmount bekleyen kareyi iptal eder, orijinali geri yazar ve dispose eder', async () => {
    const hook = await setup(), original = snapshot(hook.props.model);
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 3 }])); step();
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 4 }]));
    hook.unmount();
    expect(frames.size).toBe(0);
    expect(snapshot(hook.props.model)).toEqual(original);
    expect(sessions[0]!.dispose).toHaveBeenCalledOnce();
    step();
    expect(sessions[0]!.deform).toHaveBeenCalledOnce();
  });

  it.each(['rig', 'model'])('%s değişiminde eski oturumu kapatır ve modeli temiz bırakır', async (changed) => {
    const hook = await setup(), original = snapshot(hook.props.model);
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 3 }])); step();
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 4 }]));
    hook.rerender({ ...hook.props, ...(changed === 'rig' ? { rig: { ...rig } } : { model: model() }) });
    await waitFor(() => expect(hook.result.current.state.status).toBe('ready'));
    expect(snapshot(hook.props.model)).toEqual(original);
    expect(sessions[0]!.dispose).toHaveBeenCalledOnce();
    expect(frames.size).toBe(0);
    hook.unmount();
    expect(sessions[1]!.dispose).toHaveBeenCalledOnce();
  });

  it('callback değişimi oturumu korur ve güncel callback çalışır', async () => {
    const hook = await setup(), onFrame = vi.fn();
    hook.rerender({ ...hook.props, onFrame });
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 2 }])); step();
    expect(createNoseSession).toHaveBeenCalledOnce();
    expect(onFrame).toHaveBeenCalledOnce();
    expect(hook.props.onFrame).not.toHaveBeenCalled();
  });

  it.each([0, 3])('köşe %i hareketinde aynı yerel bitlere sahip farklı mesh köşelerini birleştirmez', async (vertex) => {
    const props = input(), second = model().meshes[0]!;
    const loaded = props.model!;
    second.position.set(4, 2, 1);
    second.rotation.y = Math.PI / 2;
    loaded.root.add(second);
    const combined = { ...loaded, meshes: [...loaded.meshes, second], vertexCount: 6 };
    props.model = combined;
    props.glbToRig = new Uint32Array([0, 1, 2, 3, 4, 5]);
    props.rigVertexCount = 6;
    const session = {
      affected: new Uint32Array([vertex]),
      deform: vi.fn<NoseSession['deform']>(() => new Float32Array([0, -0, 0.2])),
      dispose: vi.fn(),
    };
    vi.mocked(createNoseSession).mockResolvedValueOnce(session);
    const original = snapshot(combined);
    const hook = await setup(props);
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 2 }])); step();
    const changed = snapshot(combined);
    const edited = vertex === 0 ? 0 : 2, untouched = vertex === 0 ? 2 : 0;
    expect(changed[edited]).not.toEqual(original[edited]);
    expect(changed[edited + 1]).not.toEqual(original[edited + 1]);
    expect(changed[untouched]).toEqual(original[untouched]);
    expect(changed[untouched + 1]).toEqual(original[untouched + 1]);
    const untouchedMesh = combined.meshes[vertex === 0 ? 1 : 0]!;
    expect(untouchedMesh.geometry.getAttribute('position')).toHaveProperty('version', 0);
    expect(untouchedMesh.geometry.getAttribute('normal')).toHaveProperty('version', 0);
    hook.unmount();
    expect(snapshot(combined)).toEqual(original);
    expect(session.deform).toHaveBeenCalledExactlyOnceWith([{ tool: 'tip_projection', value: 2 }]);
    expect(session.dispose).toHaveBeenCalledOnce();
  });

  it('rig değişiminden sonra geç gelen eski oturumu bırakır; yalnız güncel oturum deforme eder', async () => {
    const props = input();
    const first = { affected: new Uint32Array([0]), deform: vi.fn<NoseSession['deform']>(), dispose: vi.fn() };
    let finish: (value: NoseSession) => void = () => {};
    vi.mocked(createNoseSession).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const hook = renderHook(useNoseEditor, { initialProps: props });
    expect(hook.result.current.state).toEqual({ status: 'unavailable', reason: 'loading' });
    expect(createNoseSession).toHaveBeenCalledOnce();
    hook.rerender({ ...props, rig: { ...rig } });
    await waitFor(() => expect(hook.result.current.state.status).toBe('ready'));
    expect(createNoseSession).toHaveBeenCalledTimes(2);
    expect(sessions).toHaveLength(1);
    expect(first.dispose).not.toHaveBeenCalled();
    await act(async () => { finish(first); });
    expect(first.dispose).toHaveBeenCalledOnce();
    expect(hook.result.current.state.status).toBe('ready');
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 1 }])); step();
    expect(first.deform).not.toHaveBeenCalled();
    expect(sessions[0]!.deform).toHaveBeenCalledExactlyOnceWith([{ tool: 'tip_projection', value: 1 }]);
    expect(sessions[0]!.dispose).not.toHaveBeenCalled();
    hook.unmount();
    expect(first.dispose).toHaveBeenCalledOnce();
    expect(sessions[0]!.dispose).toHaveBeenCalledOnce();
  });

  it('unmount sonrasında çözülen oturumu hemen dispose eder', async () => {
    const session = { affected: new Uint32Array([0]), deform: vi.fn<NoseSession['deform']>(), dispose: vi.fn() };
    let finish: (value: NoseSession) => void = () => {};
    vi.mocked(createNoseSession).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const hook = renderHook(useNoseEditor, { initialProps: input() });
    expect(hook.result.current.state).toEqual({ status: 'unavailable', reason: 'loading' });
    hook.unmount();
    await act(async () => { finish(session); });
    expect(session.dispose).toHaveBeenCalledOnce();
    expect(frames.size).toBe(0);
  });

  it.each(['no_model', 'no_rig', 'unsupported_model'])('%s durumunda oturum açmaz', (reason) => {
    const props = input();
    if (reason === 'no_model') props.model = null;
    else if (reason === 'no_rig') props.rig = null;
    else props.model!.meshes[0]!.geometry.setAttribute('normal', new BufferAttribute(new Uint16Array(9), 3));
    const hook = renderHook(useNoseEditor, { initialProps: props });
    expect(hook.result.current.state).toEqual({ status: 'unavailable', reason });
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 1 }]));
    expect(createNoseSession).not.toHaveBeenCalled();
    expect(frames.size).toBe(0);
  });

  it('oturum açma hatasını error ve lastError alanlarına yazar', async () => {
    vi.mocked(createNoseSession).mockRejectedValueOnce(new NoseError('invalid_rig: Geçersiz rig.'));
    const hook = renderHook(useNoseEditor, { initialProps: input() });
    await waitFor(() => expect(hook.result.current.state).toEqual({ status: 'unavailable', reason: 'error', error: 'invalid_rig' }));
    expect(hook.result.current.lastError).toBe('invalid_rig');
  });

  it.each(['mapping', 'count'])('eksik %s bilgisini invalid_mapping olarak bildirir', (missing) => {
    const props = input();
    if (missing === 'mapping') props.glbToRig = null;
    else props.rigVertexCount = null;
    const hook = renderHook(useNoseEditor, { initialProps: props });
    expect(hook.result.current.state).toEqual({ status: 'unavailable', reason: 'error', error: 'invalid_mapping' });
    expect(hook.result.current.lastError).toBe('invalid_mapping');
    expect(createNoseSession).not.toHaveBeenCalled();
  });

  it('düzenleme hatasında geometriyi korur ve sonraki başarılı çağrıda hata temizlenir', async () => {
    const hook = await setup(), original = snapshot(hook.props.model);
    vi.mocked(sessions[0]!.deform).mockImplementationOnce(() => { throw new NoseError('value_out_of_range: Sınır dışında.'); });
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 999 }])); step();
    expect(hook.result.current.lastError).toBe('value_out_of_range');
    expect(hook.result.current.state.status).toBe('ready');
    expect(snapshot(hook.props.model)).toEqual(original);
    act(() => hook.result.current.setEdits([{ tool: 'tip_projection', value: 1 }])); step();
    expect(hook.result.current.lastError).toBeNull();
  });
});
