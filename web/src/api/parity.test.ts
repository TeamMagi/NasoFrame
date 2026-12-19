// @vitest-environment node
import { describe, expect, it } from 'vitest';
import type { JobRequest, ProgressEvent } from '../contracts';
import { isCaptureValidation, isProgressEvent, isUploadInfo } from '../contracts/examples';
import { createHttpApi } from './http';
import { createMockApi } from './mock';
import { isHealthResponse, type ApiClient } from './types';

const input: JobRequest = { schema_version: 1, quality: 'high', media: [{ file_id: 'synthetic-photo', kind: 'photo', view: 'front' }] };
function scenarios(make: () => ApiClient, allowMissingUploadRoute = false) {
  it('yükleme listesini döndürür; boş liste de sözleşmeye uygundur', async () => {
    const uploads = await make().listUploads().catch((error: unknown) => {
      if (allowMissingUploadRoute) {
        expect(error).toMatchObject({ kind: 'http', status: 404, info: { code: 'not_found' } });
        return null;
      }
      throw error;
    });
    if (uploads === null) return;
    expect(Array.isArray(uploads)).toBe(true);
    expect(uploads.every(isUploadInfo)).toBe(true);
  });

  it('bilinmeyen işin doğrulama raporu için 404 döndürür', async () => {
    await expect(make().getValidation('00000000000000000000000000000000'))
      .rejects.toMatchObject({ kind: 'http', status: 404, info: { code: 'not_found' }, retryable: false });
  });

  it('güncel sağlık yanıtını döndürür', async () => {
    const api = make();
    const health = await api.health();
    expect(isHealthResponse(health)).toBe(true);
    expect(health.seat_protocol).toBe(1);
  });

  it('başarılı iş ve terminal iptali', async () => {
    const api = make(); const job = await api.createJob(input); const events: ProgressEvent[] = [];
    await api.subscribe(job.jobId, (event) => events.push(event));
    expect(events.every(isProgressEvent)).toBe(true);
    const states = [...new Set(events.map((event) => event.state))];
    expect(states.at(-1)).toBe('succeeded');
    expect(states).toContain('running');
    expect([...new Set(events.flatMap((event) => event.stage ? [event.stage] : []))]).toEqual(['ingest', 'perceive', 'fit', 'refine', 'texture', 'package']);
    const report = await api.getValidation(job.jobId);
    expect(isCaptureValidation(report)).toBe(true);
    expect(report?.photos.map((photo) => photo.file_id)).toEqual(input.media.map((media) => media.file_id));
    await expect(api.cancelJob(job.jobId)).rejects.toMatchObject({ status: 409 });
  }, 30000);
  it('yüz bulunamadığında başarısız olur', async () => {
    const api = make(); const job = await api.createJob({ ...input, media: [{ file_id: 'fake:no_face', kind: 'photo', view: 'front' }] });
    const events: ProgressEvent[] = []; await api.subscribe(job.jobId, (event) => events.push(event));
    expect(events.every(isProgressEvent)).toBe(true);
    expect(events.at(-1)).toMatchObject({ state: 'failed', stage: 'perceive', error: { code: 'no_face' } });
    await expect(api.getValidation(job.jobId)).rejects.toMatchObject({ status: 404, info: { code: 'not_found' } });
  }, 30000);
}
describe('mock sözleşmesi', () => scenarios(() => createMockApi({ loadGlb: async () => new ArrayBuffer(0), stepMs: 1 })));
// Yalnız bu testin kullandığı ortam alanı tanımlanır.
declare const process: { env: Record<string, string | undefined> };
const url = process.env.NASO_API_URL;
describe.skipIf(!url)('HTTP sözleşmesi', () => scenarios(() => createHttpApi({
  baseUrl: url ?? '', getToken: () => process.env.NASO_API_TOKEN ?? null,
}), true));

