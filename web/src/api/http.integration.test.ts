// @vitest-environment node
import { describe, expect, it } from 'vitest';
import type { ProgressEvent } from '../contracts';
import { validateExamples } from '../contracts/examples';
import { createHttpApi } from './http';

// Projede @types/node yok; yalnız bu testin kullandığı ortam alanı tanımlanır.
declare const process: { env: Record<string, string | undefined> };

const baseUrl = process.env.NASO_API_URL;
const integration = baseUrl ? describe : describe.skip;

integration('Yerel API entegrasyonu (NASO_API_URL)', () => {
  const api = createHttpApi({
    baseUrl: baseUrl ?? 'http://127.0.0.1:48080', getToken: () => process.env.NASO_API_TOKEN ?? null,
  });
  const request = validateExamples().jobRequest;

  it('health sürümlerini getirir', async () => {
    await expect(api.health()).resolves.toMatchObject({ status: 'ok', api_version: 1, schema_version: 1, seat_protocol: expect.any(Number) });
  });

  it('işi succeeded durumuna kadar izler ve dolu GLB getirir', async () => {
    const signal = AbortSignal.timeout(25000);
    const job = await api.createJob(request, signal);
    const events: ProgressEvent[] = [];
    await api.subscribe(job.jobId, (event) => events.push(event), { signal });
    expect(events.at(-1)?.state).toBe('succeeded');
    expect((await api.getGlb(job.jobId, signal)).byteLength).toBeGreaterThan(0);
  }, 30000);

  it('fake:no_face işini failed ve no_face hatasıyla bitirir', async () => {
    const signal = AbortSignal.timeout(25000);
    const job = await api.createJob({ ...request, media: [{ file_id: 'fake:no_face', kind: 'photo', view: 'front' }] }, signal);
    const events: ProgressEvent[] = [];
    await api.subscribe(job.jobId, (event) => events.push(event), { signal });
    expect(events.at(-1)).toMatchObject({ state: 'failed', error: { code: 'no_face' } });
  }, 30000);
});
