// @vitest-environment node
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { JobRequest, ProgressEvent } from '../contracts';
import { isGeometryResult, isProgressEvent } from '../contracts/examples';
import { buildSyntheticFixture } from '../fixtures/synthetic';
import { createMockApi } from './mock';
import { ApiError, isHealthResponse } from './types';

const input: JobRequest = { schema_version: 1, quality: 'high', media: [{ file_id: 'photo', kind: 'photo', view: 'front' }] };
let sequence = 0;
function setup() { return createMockApi({ loadGlb: async () => new Uint8Array([1, 2, 3]).buffer, stepMs: 10, stageSteps: 2, randomId: () => String(++sequence) }); }
beforeEach(() => { vi.useFakeTimers(); sequence = 0; });
afterEach(() => { vi.clearAllTimers(); vi.useRealTimers(); });

describe('sahte API', () => {
  it('güncel sağlık yanıtını döndürür', async () => {
    const api = setup();
    await expect(api.health()).resolves.toMatchObject({
      status: 'ok', api_version: 1, seat_protocol: 1, schema_version: 1,
    });
    expect(isHealthResponse(await api.health())).toBe(true);
    api.reset();
  });

  it('sonucun şablon özeti ve köşe sayıları üretilen sentetik fikstürle aynıdır', async () => {
    const fixture = buildSyntheticFixture();
    const api = setup();
    try {
      const job = await api.createJob(input);
      await vi.runAllTimersAsync();
      const { result } = await api.getJob(job.jobId);
      expect(result).not.toBeNull();
      expect(result?.template_hash).toBe(fixture.rig.template_hash);
      expect(result?.rig_vertex_count).toBe(fixture.vertexCount);
      expect(result?.glb_to_rig_vertex).toHaveLength(fixture.vertexCount);
    } finally {
      api.reset();
    }
  });

  it('aşamaları sırayla bildirir ve sonucu sunar', async () => {
    const api = setup(); const job = await api.createJob(input); const events: ProgressEvent[] = [];
    await expect(api.getGlb(job.jobId)).rejects.toMatchObject({ status: 409, retryable: true });
    const done = api.subscribe(job.jobId, (event) => events.push(event));
    await vi.runAllTimersAsync(); await done;
    expect(events[0]?.state).toBe('queued'); expect(events[1]?.state).toBe('running');
    expect(events.every(isProgressEvent)).toBe(true);
    const names = ['ingest', 'perceive', 'fit', 'refine', 'texture', 'package'];
    expect([...new Set(events.flatMap((e) => e.stage === null ? [] : [e.stage]))]).toEqual(names);
    for (const name of names) expect(events.filter((e) => e.state === 'running' && e.stage === name).map((e) => e.stage_progress)).toEqual([0, 0.5, 1]);
    expect(events.at(-1)?.state).toBe('succeeded');
    expect(isGeometryResult((await api.getJob(job.jobId)).result)).toBe(true);
    expect([...new Uint8Array(await api.getGlb(job.jobId))]).toEqual([1, 2, 3]);
    api.reset(); expect(vi.getTimerCount()).toBe(0);
  });
  it('yüz bulunamadığında algılamada başarısız olur', async () => {
    const api = setup(); const job = await api.createJob({ ...input, media: [{ ...input.media[0]!, file_id: 'fake:no_face' }] });
    const events: ProgressEvent[] = []; const done = api.subscribe(job.jobId, (e) => events.push(e));
    await vi.runAllTimersAsync(); await done;
    expect(events.at(-1)).toMatchObject({ state: 'failed', stage: 'perceive', error: { code: 'no_face', retryable: false } });
    expect(events.every(isProgressEvent)).toBe(true);
    await expect(api.getGlb(job.jobId)).rejects.toMatchObject({ status: 409, retryable: false });
    api.reset();
  });
  it('çalışan ve terminal işlerin iptalini sunucu gibi işler', async () => {
    const api = setup(); const job = await api.createJob(input); await vi.advanceTimersByTimeAsync(0);
    expect((await api.cancelJob(job.jobId)).state).toBe('running');
    await vi.runAllTimersAsync(); expect((await api.getJob(job.jobId)).state).toBe('cancelled');
    await expect(api.cancelJob(job.jobId)).rejects.toMatchObject({ status: 409, info: { code: 'conflict' } }); api.reset();
  });
  it('hataları ve kapasiteyi denetler', async () => {
    const api = setup();
    for (const action of [() => api.getJob('yok'), () => api.cancelJob('yok'), () => api.getGlb('yok'), () => api.subscribe('yok', () => {})]) await expect(action()).rejects.toMatchObject({ status: 404, info: { code: 'not_found' } });
    await api.createJob(input);
    await expect(api.createJob({ ...input, schema_version: 2 })).rejects.toMatchObject({ status: 400, info: { code: 'invalid_input' } });
    for (let i = 1; i < 32; i++) await api.createJob(input);
    await expect(api.createJob(input)).rejects.toMatchObject({ status: 503, retryable: true, info: { code: 'internal' } }); api.reset();
  });
  it('abonelik iptalini ve reset temizliğini gerçekleştirir', async () => {
    const api = setup(); const job = await api.createJob(input); const controller = new AbortController(); const callback = vi.fn();
    const done = api.subscribe(job.jobId, callback, { signal: controller.signal }); controller.abort(); await done;
    await vi.runAllTimersAsync(); expect(callback).toHaveBeenCalledTimes(1);
    api.reset(); expect(vi.getTimerCount()).toBe(0);
    expect(new ApiError('http')).toBeInstanceOf(Error);
  });
  it('yayın sırasında iptal edilen diğer aboneye olay göndermez', async () => {
    const api = setup(); const job = await api.createJob(input); const controller = new AbortController();
    const callback = vi.fn();
    const first = api.subscribe(job.jobId, (event) => { if (event.state === 'running') controller.abort(); });
    const second = api.subscribe(job.jobId, callback, { signal: controller.signal });
    await vi.runAllTimersAsync(); await Promise.all([first, second]);
    expect(callback).toHaveBeenCalledTimes(1);
    expect(callback.mock.calls[0]?.[0]).toMatchObject({ state: 'queued' });
    api.reset();
  });
  it('önceden iptal edilmiş sinyalle bilinmeyen işe abone olmaz', async () => {
    const api = setup(); const controller = new AbortController(); const callback = vi.fn();
    controller.abort();
    await expect(api.subscribe('yok', callback, { signal: controller.signal })).resolves.toBeUndefined();
    expect(callback).not.toHaveBeenCalled();
    api.reset();
  });
  it('geri çağrı hatası aboneliği reddederken iş ve diğer aboneler ilerler', async () => {
    const api = setup(); const job = await api.createJob(input); const error = new Error('Geri çağrı hatası');
    const failing = vi.fn((event: ProgressEvent) => { if (event.state === 'running') throw error; });
    const rejected = expect(api.subscribe(job.jobId, failing)).rejects.toBe(error);
    const events: ProgressEvent[] = [];
    const done = api.subscribe(job.jobId, (event) => events.push(event));
    await vi.runAllTimersAsync(); await rejected; await done;
    expect(failing).toHaveBeenCalledTimes(2);
    expect(events.at(-1)?.state).toBe('succeeded');
    expect((await api.getJob(job.jobId)).state).toBe('succeeded');
    api.reset();
  });
  it('en eski terminal işi siler', async () => {
    const api = setup();
    for (let i = 0; i < 129; i++) { const job = await api.createJob(input); await api.cancelJob(job.jobId); }
    await expect(api.getJob('1')).rejects.toMatchObject({ status: 404 });
    expect((await api.getJob('2')).state).toBe('cancelled'); api.reset();
  });
});

