import { act, renderHook, waitFor } from '@testing-library/react';
import { Object3D } from 'three';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiError, createMockApi } from '../api';
import { ApiProvider } from '../api/ApiContext';
import type { JobStatusResponse } from '../contracts';
import { loadModel, type LoadedModel } from './loadModel';
import { useViewerModel, type ViewerSource } from './useViewerModel';

vi.mock('./loadModel', async (original) => ({ ...await original<typeof import('./loadModel')>(), loadModel: vi.fn() }));

const result: NonNullable<JobStatusResponse['result']> = {
  schema_version: 1, job_id: '1', template_hash: 'test', glb_file_id: 'glb', rig_file_id: 'rig',
  rig_vertex_count: 1, glb_to_rig_vertex: [0], scale: { factor: 1, sigma_rel: 0, source: 'ipd_prior', estimated: true },
  measurements: { nose_length_mm: 1, tip_projection_mm: 1, alar_width_mm: 1, nasofrontal_angle_deg: 1, nasolabial_angle_deg: 1, dorsal_deviation_mm: 1 }, used_views: [], skipped_views: [],
};
const job: JobStatusResponse = { schema_version: 1, job_id: '1', state: 'succeeded', stage: null, stage_progress: null, error: null, result };
function model(): LoadedModel { return { root: new Object3D(), meshes: [], vertexCount: 1, bounds: { center: [0, 0, 0], radius: 1 }, dispose: vi.fn() }; }
function setup(source: ViewerSource) {
  const api = createMockApi({ loadGlb: async () => new ArrayBuffer(0) });
  vi.spyOn(api, 'getJob').mockResolvedValue(job);
  vi.spyOn(api, 'getGlb').mockResolvedValue(new ArrayBuffer(0));
  const hook = renderHook(({ value }: { value: ViewerSource }) => useViewerModel(value), { initialProps: { value: source }, wrapper: ({ children }) => <ApiProvider client={api}>{children}</ApiProvider> });
  return { api, ...hook };
}
afterEach(() => { vi.clearAllMocks(); });

describe('model kaynağı', () => {
  it('başarılı işi ve eşlemesini yükler', async () => {
    const loaded = model(); vi.mocked(loadModel).mockResolvedValue(loaded);
    const { result: state } = setup({ kind: 'job', jobId: '1' });
    await waitFor(() => expect(state.current).toEqual({ status: 'ready', model: loaded }));
  });
  it('hazır olmayan işi bildirir', async () => {
    const api = createMockApi({ loadGlb: async () => new ArrayBuffer(0) });
    vi.spyOn(api, 'getJob').mockResolvedValue({ ...job, state: 'running' });
    const { result: state } = renderHook(() => useViewerModel({ kind: 'job', jobId: '1' }), { wrapper: ({ children }) => <ApiProvider client={api}>{children}</ApiProvider> });
    await waitFor(() => expect(state.current).toEqual({ status: 'error', reason: 'not_ready' }));
  });
  it('404 yanıtını bildirir', async () => {
    const api = createMockApi({ loadGlb: async () => new ArrayBuffer(0) });
    vi.spyOn(api, 'getJob').mockRejectedValue(new ApiError('http', '', 404));
    const { result: state } = renderHook(() => useViewerModel({ kind: 'job', jobId: '1' }), { wrapper: ({ children }) => <ApiProvider client={api}>{children}</ApiProvider> });
    await waitFor(() => expect(state.current).toEqual({ status: 'error', reason: 'not_found' }));
  });
  it('uyumsuz eşlemeyi reddeder ve modeli bırakır', async () => {
    const loaded = model(); loaded.vertexCount = 2; vi.mocked(loadModel).mockResolvedValue(loaded);
    const { result: state } = setup({ kind: 'job', jobId: '1' });
    await waitFor(() => expect(state.current).toEqual({ status: 'error', reason: 'mapping_mismatch' }));
    expect(loaded.dispose).toHaveBeenCalledOnce();
  });
  it('geç gelen eski modeli bırakır ve sonuncuyu gösterir', async () => {
    let finish: (value: LoadedModel) => void = () => {};
    const old = model(), current = model();
    vi.mocked(loadModel).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; })).mockResolvedValueOnce(current);
    const hook = setup({ kind: 'job', jobId: '1' });
    await waitFor(() => expect(loadModel).toHaveBeenCalledTimes(1));
    hook.rerender({ value: { kind: 'job', jobId: '2' } });
    await waitFor(() => expect(hook.result.current).toEqual({ status: 'ready', model: current }));
    await act(async () => { finish(old); });
    expect(old.dispose).toHaveBeenCalledOnce();
    expect(hook.result.current).toEqual({ status: 'ready', model: current });
  });
  it('kaldırılırken isteği iptal eder', async () => {
    const api = createMockApi({ loadGlb: async () => new ArrayBuffer(0) });
    let signal: AbortSignal | undefined;
    vi.spyOn(api, 'getJob').mockImplementation((_id, value) => { signal = value; return new Promise(() => {}); });
    const hook = renderHook(() => useViewerModel({ kind: 'job', jobId: '1' }), { wrapper: ({ children }) => <ApiProvider client={api}>{children}</ApiProvider> });
    hook.unmount(); expect(signal?.aborted).toBe(true);
  });
});
