// @vitest-environment node
import { afterEach, describe, expect, it, vi } from 'vitest';
import openapi from '../../../docs/api/openapi.json';
import type { ErrorInfo, ProgressEvent, UploadInfo } from '../contracts';
import { validateExamples } from '../contracts/examples';
import { createHttpApi } from './http';
import { ApiError, isHealthResponse } from './types';

const examples = validateExamples();
const health = openapi.components.schemas.HealthResponse.example;
const created = openapi.paths['/v1/jobs'].post.responses['202'].content['application/json'].example;
const notFound = openapi.components.responses.NotFound.content['application/json'].example;
const baseUrl = 'http://127.0.0.1:48080';
const upload: UploadInfo = {
  id: 'upload-1', file_id: 'synthetic-photo', kind: 'photo', view: 'front', size: 1024,
  capture_id: 'capture-1', device_name: 'Klinik telefonu (örnek)', completed_at: 1700000000, bound: false,
};

function progress(state: ProgressEvent['state'], message: string | null = null): ProgressEvent {
  return { ...examples.progressEvent, state, message };
}

function event(value: unknown, id = '1'): string {
  return `id: ${id}\ndata: ${JSON.stringify(value)}\n\n`;
}

function streamResponse(parts: string[], close = true, cancel = () => undefined): Response {
  const encoder = new TextEncoder();
  return new Response(new ReadableStream<Uint8Array>({
    start(controller) {
      for (const part of parts) controller.enqueue(encoder.encode(part));
      if (close) controller.close();
    },
    cancel,
  }), { headers: { 'Content-Type': 'text/event-stream; charset=utf-8' } });
}

function setup(...responses: Response[]) {
  const fetcher = vi.fn<typeof fetch>();
  for (const response of responses) fetcher.mockResolvedValueOnce(response);
  return { fetcher, api: createHttpApi({ baseUrl, fetch: fetcher, reconnectDelayMs: 0 }) };
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('HTTP istemcisi', () => {
  it('yükleme listesini ve boş listeyi doğrular, GET başlıklarını ve sinyali iletir', async () => {
    const fetcher = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(Response.json([upload]))
      .mockResolvedValueOnce(Response.json([]));
    const api = createHttpApi({ baseUrl, fetch: fetcher, getToken: () => 'sentetik-token' });
    const { signal } = new AbortController();
    await expect(api.listUploads(signal)).resolves.toEqual([upload]);
    await expect(api.listUploads(signal)).resolves.toEqual([]);
    for (const [url, init] of fetcher.mock.calls) {
      expect(url).toBe(`${baseUrl}/v1/link/uploads`);
      expect(init?.method).toBe('GET');
      expect(init?.signal).toBe(signal);
      expect(new Headers(init?.headers).get('Accept')).toBe('application/json');
      expect(new Headers(init?.headers).get('Authorization')).toBe('Bearer sentetik-token');
    }
  });

  it('doğrulama raporunu korumayla okur, iş kimliğini kodlar ve sinyali iletir', async () => {
    const { api, fetcher } = setup(Response.json(examples.captureValidation));
    const { signal } = new AbortController();
    await expect(api.getValidation('iş/a ?#', signal)).resolves.toEqual(examples.captureValidation);
    expect(fetcher.mock.calls[0]?.[0]).toBe(`${baseUrl}/v1/jobs/${encodeURIComponent('iş/a ?#')}/validation`);
    const init = fetcher.mock.calls[0]?.[1];
    expect(init?.method).toBe('GET');
    expect(init?.signal).toBe(signal);
    expect(new Headers(init?.headers).get('Accept')).toBe('application/json');
  });

  it('yalnız yeniden denenebilir 409 conflict doğrulama yanıtında null döndürür', async () => {
    const pending: ErrorInfo = { ...notFound, code: 'conflict', retryable: true };
    const { api } = setup(Response.json(pending, { status: 409 }),
      Response.json({ ...pending, retryable: false }, { status: 409 }),
      Response.json({ ...pending, code: 'internal' }, { status: 409 }),
      Response.json({}, { status: 409 }));
    await expect(api.getValidation('1')).resolves.toBeNull();
    for (let i = 0; i < 3; i++) {
      await expect(api.getValidation('1')).rejects.toMatchObject({ kind: 'http', status: 409 });
    }
  });

  it.each([401, 403, 404])('yükleme ve doğrulama uçlarında %s durumunu ve ErrorInfo bilgisini korur', async (status) => {
    const { api } = setup(Response.json(notFound, { status }), Response.json(notFound, { status }));
    for (const action of [() => api.listUploads(), () => api.getValidation('1')]) {
      await expect(action()).rejects.toMatchObject({ kind: 'http', status, info: notFound, retryable: false });
    }
  });

  it.each([
    null, {}, [upload, {}], [{ ...upload, kind: 'audio' }], [{ ...upload, view: 'back' }],
    [{ ...upload, size: -1 }], [{ ...upload, completed_at: 0.5 }], [{ ...upload, extra: true }],
  ].map((body) => ({ body })))('bozuk yükleme listesini protocol olarak reddeder: $body', async ({ body }) => {
    const { api } = setup(Response.json(body));
    await expect(api.listUploads()).rejects.toMatchObject({ kind: 'protocol', status: 200 });
  });

  it.each([
    null, {}, { ...examples.captureValidation, schema_version: 2 },
    { ...examples.captureValidation, issues: [{ code: 'hair_occlusion', severity: 'info' }] },
    { ...examples.captureValidation, photos: [{ file_id: 'eksik' }] },
  ])('bozuk doğrulama raporunu protocol olarak reddeder: %j', async (body) => {
    const { api } = setup(Response.json(body));
    await expect(api.getValidation('1')).rejects.toMatchObject({ kind: 'protocol', status: 200 });
  });

  it('yeni uçlarda bozuk JSON ve beklenmeyen başarı kodunu reddeder', async () => {
    const { api } = setup(new Response('{'), new Response('{'),
      Response.json([upload], { status: 201 }), new Response(null, { status: 204 }));
    await expect(api.listUploads()).rejects.toMatchObject({ kind: 'protocol' });
    await expect(api.getValidation('1')).rejects.toMatchObject({ kind: 'protocol' });
    await expect(api.listUploads()).rejects.toMatchObject({ kind: 'protocol', status: 201 });
    await expect(api.getValidation('1')).rejects.toMatchObject({ kind: 'protocol', status: 204 });
  });

  it('health yanıtını ve isteğin başlıklarını doğrular', async () => {
    const { api, fetcher } = setup(Response.json(health));
    await expect(api.health()).resolves.toEqual(health);
    expect(fetcher.mock.calls[0]?.[0]).toBe(`${baseUrl}/v1/health`);
    const headers = new Headers(fetcher.mock.calls[0]?.[1]?.headers);
    expect(headers.get('Accept')).toBe('application/json');
    expect(headers.has('Authorization')).toBe(false);
    expect(headers.has('Content-Type')).toBe(false);
  });

  it('varsayılan fetch işlevini globalThis bağlamıyla çağırır', async () => {
    const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async function (this: unknown) {
      expect(this).toBe(globalThis);
      return Response.json(health);
    });
    await expect(createHttpApi({ baseUrl }).health()).resolves.toEqual(health);
    expect(fetcher).toHaveBeenCalledOnce();
  });

  it('HealthResponse sabitlerini, zorunlu alanları ve ek alan yasağını uygular', () => {
    expect(isHealthResponse(health)).toBe(true);
    for (const value of [null, [], {}, { ...health, status: 'hazır' }, { ...health, api_version: 2 },
      { ...health, schema_version: 2 }, { status: 'ok', api_version: 1 },
      { status: 'ok', api_version: 1, schema_version: 1 }, { ...health, seat_protocol: 0 },
      { ...health, seat_protocol: 1.5 }, { ...health, extra: true }]) {
      expect(isHealthResponse(value)).toBe(false);
    }
  });

  it('createJob 202 gövdesini, iş kimliğini ve Location başlığını döndürür', async () => {
    const location = `/v1/jobs/${created.job_id}`;
    const { api, fetcher } = setup(Response.json(created, { status: 202, headers: { Location: location } }));
    await expect(api.createJob(examples.jobRequest)).resolves.toEqual({ jobId: created.job_id, location, status: created });
    expect(fetcher.mock.calls[0]?.[0]).toBe(`${baseUrl}/v1/jobs`);
    const init = fetcher.mock.calls[0]?.[1];
    expect(init?.method).toBe('POST');
    expect(new Headers(init?.headers).get('Content-Type')).toBe('application/json');
    expect(init?.body).toBe(JSON.stringify(examples.jobRequest));
  });

  it('Location bulunmadığında null döndürür', async () => {
    const { api } = setup(Response.json(created, { status: 202 }));
    expect((await api.createJob(examples.jobRequest)).location).toBeNull();
  });

  it('getJob ve gövdesiz cancelJob JobStatusResponse döndürür, kimliği kodlar', async () => {
    const cancelled = { ...examples.jobStatus, state: 'cancelled', result: null };
    const { api, fetcher } = setup(Response.json(examples.jobStatus), Response.json(cancelled));
    await expect(api.getJob('iş/a ?#')).resolves.toEqual(examples.jobStatus);
    await expect(api.cancelJob('iş/a ?#')).resolves.toEqual(cancelled);
    expect(fetcher.mock.calls.map(([url]) => url)).toEqual([
      `${baseUrl}/v1/jobs/${encodeURIComponent('iş/a ?#')}`,
      `${baseUrl}/v1/jobs/${encodeURIComponent('iş/a ?#')}/cancel`,
    ]);
    expect(fetcher.mock.calls[1]?.[1]?.method).toBe('POST');
    expect(fetcher.mock.calls[1]?.[1]?.body).toBeUndefined();
  });

  it('GLB baytlarını ArrayBuffer olarak döndürür ve kimliği kodlar', async () => {
    const bytes = new Uint8Array([0x67, 0x6c, 0x54, 0x46]);
    const { api, fetcher } = setup(new Response(bytes, { headers: { 'Content-Type': 'model/gltf-binary' } }));
    const buffer = await api.getGlb('a/b');
    expect(buffer).toBeInstanceOf(ArrayBuffer);
    expect(new Uint8Array(buffer)).toEqual(bytes);
    expect(fetcher.mock.calls[0]?.[0]).toBe(`${baseUrl}/v1/jobs/a%2Fb/glb`);
    expect(new Headers(fetcher.mock.calls[0]?.[1]?.headers).get('Accept')).toBe('model/gltf-binary');
  });

  it('404 not_found yanıtını tipli HTTP hatası olarak döndürür', async () => {
    const { api } = setup(Response.json(notFound, { status: 404 }));
    await expect(api.getJob('yok')).rejects.toMatchObject({
      name: 'ApiError', kind: 'http', status: 404, info: { code: 'not_found' }, retryable: false,
    });
  });

  it.each([new Response('HTML hata', { status: 500 }), Response.json({ code: 'not_found' }, { status: 404 })])
    ('ErrorInfo olmayan hata gövdesinde info null kalır', async (response) => {
      const { api } = setup(response);
      await expect(api.health()).rejects.toMatchObject({ kind: 'http', status: response.status, info: null, retryable: false });
    });

  it('retryable varsa ErrorInfo değerini kullanır, yoksa yalnız ağ hatasını tekrar denenebilir sayar', () => {
    const info: ErrorInfo = { code: 'conflict', message: 'Henüz hazır değil.', stage: null, file_id: null, view: null, retryable: true };
    expect(new ApiError('http', 'Hata', 409, info).retryable).toBe(true);
    expect(new ApiError('network', 'Hata', null, { ...info, retryable: false }).retryable).toBe(false);
    expect(new ApiError('network').retryable).toBe(true);
    expect(new ApiError('protocol').retryable).toBe(false);
    expect(new ApiError('aborted').retryable).toBe(false);
    expect(new ApiError('http')).toBeInstanceOf(Error);
  });

  it('geçersiz JSON ve sözleşmeye uymayan başarı gövdelerini protocol olarak reddeder', async () => {
    const { api } = setup(new Response('{'), Response.json({}), Response.json({}, { status: 202 }), Response.json({}), Response.json({}));
    await expect(api.health()).rejects.toMatchObject({ kind: 'protocol' });
    await expect(api.health()).rejects.toMatchObject({ kind: 'protocol' });
    await expect(api.createJob(examples.jobRequest)).rejects.toMatchObject({ kind: 'protocol' });
    await expect(api.getJob('1')).rejects.toMatchObject({ kind: 'protocol' });
    await expect(api.cancelJob('1')).rejects.toMatchObject({ kind: 'protocol' });
  });

  it('yanlış başarı kodunu ve GLB içerik türünü reddeder', async () => {
    const { api } = setup(Response.json(health, { status: 202 }), Response.json(examples.jobStatus));
    await expect(api.health()).rejects.toMatchObject({ kind: 'protocol' });
    await expect(api.getGlb('1')).rejects.toMatchObject({ kind: 'protocol' });
  });

  it('fetch reddini network, AbortError reddini aborted olarak sınıflandırır', async () => {
    const { api, fetcher } = setup();
    fetcher.mockRejectedValueOnce(new TypeError('bağlantı kesildi'))
      .mockRejectedValueOnce(new DOMException('iptal', 'AbortError'));
    await expect(api.health()).rejects.toMatchObject({ kind: 'network', status: null, retryable: true });
    await expect(api.health()).rejects.toMatchObject({ kind: 'aborted', status: null, retryable: false });
  });

  it('gövde okunurken ağ kopmasını network olarak sınıflandırır', async () => {
    const broken = () => new ReadableStream<Uint8Array>({ start(controller) { controller.error(new TypeError('kopma')); } });
    const { api } = setup(new Response(broken()), new Response(broken(), { headers: { 'Content-Type': 'model/gltf-binary' } }));
    await expect(api.health()).rejects.toMatchObject({ kind: 'network' });
    await expect(api.getGlb('1')).rejects.toMatchObject({ kind: 'network' });
  });

  it('token değerini her istekte yeniden okur ve yalnız doluyken Authorization gönderir', async () => {
    let token: string | null = null;
    const fetcher = vi.fn<typeof fetch>().mockImplementation(async () => Response.json(health));
    const api = createHttpApi({ baseUrl: `${baseUrl}///`, fetch: fetcher, getToken: () => token });
    for (const value of [null, 'sentetik-token', '', 'yeni-token']) {
      token = value;
      await api.health();
    }
    expect(fetcher.mock.calls.map(([, init]) => new Headers(init?.headers).get('Authorization')))
      .toEqual([null, 'Bearer sentetik-token', null, 'Bearer yeni-token']);
    expect(fetcher.mock.calls.every(([url]) => url === `${baseUrl}/v1/health`)).toBe(true);
  });

  it('tüm tekil isteklere isteğe bağlı AbortSignal iletir', async () => {
    const { api, fetcher } = setup(Response.json(health), Response.json(created, { status: 202 }),
      Response.json(examples.jobStatus), Response.json(examples.jobStatus),
      new Response('glTF', { headers: { 'Content-Type': 'model/gltf-binary' } }));
    const { signal } = new AbortController();
    await api.health(signal);
    await api.createJob(examples.jobRequest, signal);
    await api.getJob('1', signal);
    await api.cancelJob('1', signal);
    await api.getGlb('1', signal);
    expect(fetcher.mock.calls.every(([, init]) => init?.signal === signal)).toBe(true);
  });
});

describe('Fetch tabanlı SSE aboneliği', () => {
  it('parçalı UTF-8 akışında olayları sırayla iletir ve terminal olayda açık akışı kapatır', async () => {
    const values = [progress('queued'), progress('running', 'Türkçe ışık'), progress('succeeded')];
    const text = values.map((value, index) => event(value, String(index + 1))).join('');
    const bytes = new TextEncoder().encode(text + event(progress('running'), '4'));
    const cancel = vi.fn();
    const response = new Response(new ReadableStream<Uint8Array>({
      start(controller) { for (const byte of bytes) controller.enqueue(new Uint8Array([byte])); },
      cancel,
    }), { headers: { 'Content-Type': 'text/event-stream' } });
    const { api, fetcher } = setup(response);
    const received: ProgressEvent[] = [];
    await expect(api.subscribe('a/b', (value) => received.push(value))).resolves.toBeUndefined();
    expect(received).toEqual(values);
    expect(cancel).toHaveBeenCalledOnce();
    expect(fetcher.mock.calls[0]?.[0]).toBe(`${baseUrl}/v1/jobs/a%2Fb/events`);
    expect(new Headers(fetcher.mock.calls[0]?.[1]?.headers).get('Accept')).toBe('text/event-stream');
    expect(new Headers(fetcher.mock.calls[0]?.[1]?.headers).has('Authorization')).toBe(false);
  });

  it.each(['succeeded', 'failed', 'cancelled'] satisfies ProgressEvent['state'][])
    ('%s terminal olayından sonraki olayları aynı parçada olsa da iletmez', async (state) => {
      const { api } = setup(streamResponse([event(progress(state)) + event(progress('running'))]));
      const onEvent = vi.fn();
      await api.subscribe('1', onEvent);
      expect(onEvent).toHaveBeenCalledExactlyOnceWith(progress(state));
    });

  it('204 yanıtında olay iletmeden ve tekrar bağlanmadan çözülür', async () => {
    const { api, fetcher } = setup(new Response(null, { status: 204 }));
    const onEvent = vi.fn();
    await expect(api.subscribe('1', onEvent)).resolves.toBeUndefined();
    expect(onEvent).not.toHaveBeenCalled();
    expect(fetcher).toHaveBeenCalledOnce();
  });

  it('bozuk JSON ve geçersiz olayları onError(protocol) ile bildirip atlar', async () => {
    const { api } = setup(streamResponse(['data: {\n\n', event({ state: 'running' }), event(progress('cancelled'))]));
    const onEvent = vi.fn();
    const onError = vi.fn();
    await api.subscribe('1', onEvent, { onError });
    expect(onEvent).toHaveBeenCalledExactlyOnceWith(progress('cancelled'));
    expect(onError).toHaveBeenCalledTimes(2);
    expect(onError.mock.calls.every(([error]) => error instanceof ApiError && error.kind === 'protocol')).toBe(true);
  });

  it.each(['running', 'succeeded'] satisfies ProgressEvent['state'][])
    ('%s olayında onEvent hatasını değiştirmeden reddeder ve okuyucuyu temizler', async (state) => {
      const cancel = vi.fn();
      const response = streamResponse([event(progress(state)) + event(progress('running'))], false, cancel);
      const { api, fetcher } = setup(response);
      const failure = new TypeError('Olay işlenemedi.');
      const onEvent = vi.fn(() => { throw failure; });
      const onError = vi.fn();
      await expect(api.subscribe('1', onEvent, { onError })).rejects.toBe(failure);
      expect(fetcher).toHaveBeenCalledOnce();
      expect(onEvent).toHaveBeenCalledOnce();
      expect(onError).not.toHaveBeenCalled();
      expect(cancel).toHaveBeenCalledOnce();
      expect(response.body?.locked).toBe(false);
    });

  it.each(['data: {\n\n', event({ state: 'running' })])
    ('ayrıştırıcı içindeki onError hatasını değiştirmeden reddeder: %j', async (message) => {
      const cancel = vi.fn();
      const response = streamResponse([message + event(progress('succeeded'))], false, cancel);
      const { api, fetcher } = setup(response);
      const failure = new Error('Hata bildirilemedi.');
      const onEvent = vi.fn();
      const onError = vi.fn(() => { throw failure; });
      await expect(api.subscribe('1', onEvent, { onError })).rejects.toBe(failure);
      expect(fetcher).toHaveBeenCalledOnce();
      expect(onEvent).not.toHaveBeenCalled();
      expect(onError).toHaveBeenCalledOnce();
      expect(cancel).toHaveBeenCalledOnce();
      expect(response.body?.locked).toBe(false);
    });

  it('ağ hatasını bildiren onError fırlatırsa yeniden bağlanmaz', async () => {
    const { api, fetcher } = setup(streamResponse([]));
    const failure = new Error('Hata bildirilemedi.');
    await expect(api.subscribe('1', () => undefined, { onError: () => { throw failure; } })).rejects.toBe(failure);
    expect(fetcher).toHaveBeenCalledOnce();
  });

  it('akış kopunca yeniden bağlanır, yeni snapshot dahil tüm olayları iletir', async () => {
    const first = progress('running');
    const snapshot = progress('running', 'Yeni anlık durum.');
    const last = progress('succeeded');
    const { api, fetcher } = setup(streamResponse([event(first, '9')]),
      streamResponse([event(snapshot, '1'), event(last, '2')]));
    const received: ProgressEvent[] = [];
    const onError = vi.fn();
    await api.subscribe('1', (value) => received.push(value), { onError });
    expect(received).toEqual([first, snapshot, last]);
    expect(onError).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ kind: 'network' }));
    expect(fetcher).toHaveBeenCalledTimes(2);
  });

  it('kopma sırasında biten işin son durumunu iletir', async () => {
    const last = progress('succeeded');
    let calls = 0;
    // Sunucu gibi davranır: Last-Event-ID varsa bitmiş işe 204, yoksa son anlık durumu döner.
    const fetcher = vi.fn<typeof fetch>(async (_url, init) => {
      calls += 1;
      if (calls === 1) return streamResponse([event(progress('running'), '9')]);
      if (new Headers(init?.headers).has('Last-Event-ID')) return new Response(null, { status: 204 });
      return streamResponse([event(last, '1')]);
    });
    const api = createHttpApi({ baseUrl, fetch: fetcher, reconnectDelayMs: 0 });
    const received: ProgressEvent[] = [];
    await api.subscribe('1', (value) => received.push(value));
    expect(received.at(-1)).toEqual(last);
    expect(fetcher).toHaveBeenCalledTimes(2);
  });

  it('SSE retry değerini bağlantılar arasında korur', async () => {
    vi.useFakeTimers();
    const { fetcher } = setup(streamResponse(['retry: 15\n', event(progress('running'), '8')]),
      streamResponse([event(progress('running'), '1')]), new Response(null, { status: 204 }));
    const api = createHttpApi({ baseUrl, fetch: fetcher, reconnectDelayMs: 9000 });
    const pending = api.subscribe('1', () => undefined);
    await vi.advanceTimersByTimeAsync(14);
    expect(fetcher).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(fetcher).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(15);
    await pending;
    expect(fetcher).toHaveBeenCalledTimes(3);
  });

  it('büyük SSE retry değerinde en çok 60000 ms bekler', async () => {
    vi.useFakeTimers();
    const { api, fetcher } = setup(streamResponse(['retry: 99999999999\n', event(progress('running'))]),
      new Response(null, { status: 204 }));
    const pending = api.subscribe('1', () => undefined);
    await vi.advanceTimersByTimeAsync(59_999);
    expect(fetcher).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(1);
    await pending;
    expect(fetcher).toHaveBeenCalledTimes(2);
  });

  it('fetch ağ hatasında tekrar bağlanır ve token başlığını yeniler', async () => {
    const fetcher = vi.fn<typeof fetch>().mockRejectedValueOnce(new TypeError('kopma'))
      .mockResolvedValueOnce(new Response(null, { status: 204 }));
    const getToken = vi.fn<() => string | null>().mockReturnValueOnce('ilk').mockReturnValueOnce('ikinci');
    const api = createHttpApi({ baseUrl, fetch: fetcher, getToken, reconnectDelayMs: 0 });
    await api.subscribe('1', () => undefined);
    expect(fetcher.mock.calls.map(([, init]) => new Headers(init?.headers).get('Authorization')))
      .toEqual(['Bearer ilk', 'Bearer ikinci']);
  });

  it('okuyucu hatasında yeniden bağlanır', async () => {
    let reads = 0;
    const response = new Response(new ReadableStream<Uint8Array>({
      pull(controller) {
        if (reads++ === 0) controller.enqueue(new TextEncoder().encode(event(progress('running'), '42')));
        else controller.error(new TypeError('kopma'));
      },
    }), { headers: { 'Content-Type': 'text/event-stream' } });
    const { api, fetcher } = setup(response, new Response(null, { status: 204 }));
    await api.subscribe('1', () => undefined);
    expect(fetcher).toHaveBeenCalledTimes(2);
  });

  it('yalnız anlık durum gönderen bağlantılarda maxReconnects sınırından sonra reddeder', async () => {
    const { api, fetcher } = setup(...Array.from({ length: 3 }, (_, index) =>
      streamResponse([event(progress(index % 2 === 0 ? 'queued' : 'running', `Anlık durum ${index + 1}`))])));
    const onEvent = vi.fn();
    await expect(api.subscribe('1', onEvent, { maxReconnects: 2 })).rejects.toMatchObject({ kind: 'network' });
    expect(fetcher).toHaveBeenCalledTimes(3);
    expect(onEvent).toHaveBeenCalledTimes(3);
  });

  it('anlık durumdan sonraki geçerli olaylarda sayacı sıfırlayarak altı kopmadan sonra çözülür', async () => {
    const values = [
      ...Array.from({ length: 6 }, (_, index) => [progress('running'), progress('running', `İlerleme ${index + 1}`)]),
      [progress('succeeded')],
    ];
    const { api, fetcher } = setup(...values.map((stream) =>
      streamResponse(stream.map((value, index) => event(value, String(index + 1))))));
    const received: ProgressEvent[] = [];
    await expect(api.subscribe('1', (value) => received.push(value), { maxReconnects: 2 }))
      .resolves.toBeUndefined();
    expect(fetcher).toHaveBeenCalledTimes(7);
    expect(received).toEqual(values.flat());
  });

  it('maxReconnects aşılınca son hatayla reddeder', async () => {
    const { api, fetcher } = setup(streamResponse([]), streamResponse([]), streamResponse([]));
    const onError = vi.fn();
    await expect(api.subscribe('1', () => undefined, { maxReconnects: 2, onError }))
      .rejects.toMatchObject({ kind: 'network', retryable: true });
    expect(fetcher).toHaveBeenCalledTimes(3);
    expect(onError).toHaveBeenCalledTimes(3);
  });

  it.each([undefined, -1, Number.NaN, Number.POSITIVE_INFINITY])
    ('geçersiz veya eksik maxReconnects (%s) için varsayılan beş denemeyi kullanır', async (maxReconnects) => {
      const { api, fetcher } = setup();
      fetcher.mockImplementation(async () => streamResponse([]));
      await expect(api.subscribe('1', () => undefined, { maxReconnects })).rejects.toMatchObject({ kind: 'network' });
      expect(fetcher).toHaveBeenCalledTimes(6);
    });

  it.each([400, 403, 404, 409, 429])('%s yanıtında yeniden bağlanmaz', async (status) => {
    const { api, fetcher } = setup(Response.json(notFound, { status }));
    await expect(api.subscribe('1', () => undefined)).rejects.toMatchObject({ kind: 'http', status, info: { code: 'not_found' } });
    expect(fetcher).toHaveBeenCalledOnce();
  });

  it('503 Retry-After değerini saniye olarak uygular', async () => {
    vi.useFakeTimers();
    const { api, fetcher } = setup(Response.json({ ...notFound, code: 'internal', retryable: true },
      { status: 503, headers: { 'Retry-After': '2' } }), new Response(null, { status: 204 }));
    const pending = api.subscribe('1', () => undefined);
    await vi.advanceTimersByTimeAsync(1999);
    expect(fetcher).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(1);
    await pending;
    expect(fetcher).toHaveBeenCalledTimes(2);
  });

  it.each(['99999999999', '9'.repeat(400)])
    ('büyük 503 Retry-After değerinde en çok 60000 ms bekler: %s', async (retryAfter) => {
      vi.useFakeTimers();
      const { api, fetcher } = setup(Response.json(notFound,
        { status: 503, headers: { 'Retry-After': retryAfter } }), new Response(null, { status: 204 }));
      const pending = api.subscribe('1', () => undefined);
      await vi.advanceTimersByTimeAsync(59_999);
      expect(fetcher).toHaveBeenCalledOnce();
      await vi.advanceTimersByTimeAsync(1);
      await pending;
      expect(fetcher).toHaveBeenCalledTimes(2);
    });

  it('SSE olmayan yanıtı yeniden bağlanmadan protocol olarak reddeder', async () => {
    const { api, fetcher } = setup(Response.json({}));
    await expect(api.subscribe('1', () => undefined)).rejects.toMatchObject({ kind: 'protocol' });
    expect(fetcher).toHaveBeenCalledOnce();
  });

  it('onError sırasında iptal edilen abonelik kalıcı hatada da normal çözülür', async () => {
    const controller = new AbortController();
    const { api, fetcher } = setup(Response.json(notFound, { status: 404 }));
    await expect(api.subscribe('1', () => undefined, {
      signal: controller.signal,
      onError: () => controller.abort(),
    })).resolves.toBeUndefined();
    expect(fetcher).toHaveBeenCalledOnce();
  });

  it('AbortSignal bekleyen okuyucuyu cancel ile kapatır ve normal çözülür', async () => {
    const controller = new AbortController();
    const cancel = vi.fn();
    const { api, fetcher } = setup(streamResponse([event(progress('running'))], false, cancel));
    const onError = vi.fn();
    await expect(api.subscribe('1', () => queueMicrotask(() => controller.abort()), { signal: controller.signal, onError }))
      .resolves.toBeUndefined();
    expect(cancel).toHaveBeenCalledOnce();
    expect(onError).not.toHaveBeenCalled();
    expect(fetcher.mock.calls[0]?.[1]?.signal?.aborted).toBe(true);
  });

  it('önceden iptal edilmiş abonelik fetch çağırmadan çözülür', async () => {
    const controller = new AbortController();
    controller.abort();
    const { api, fetcher } = setup();
    await expect(api.subscribe('1', () => undefined, { signal: controller.signal })).resolves.toBeUndefined();
    expect(fetcher).not.toHaveBeenCalled();
  });

  it('bağlantı kurulurken iptal normal çözülür', async () => {
    const controller = new AbortController();
    const { api, fetcher } = setup();
    fetcher.mockImplementation((_url, init) => new Promise<Response>((_resolve, reject) => {
      init?.signal?.addEventListener('abort', () => reject(new DOMException('iptal', 'AbortError')), { once: true });
      queueMicrotask(() => controller.abort());
    }));
    await expect(api.subscribe('1', () => undefined, { signal: controller.signal })).resolves.toBeUndefined();
    expect(fetcher).toHaveBeenCalledOnce();
  });

  it('iptal yeniden bağlantı beklemesini ve zamanlayıcıyı temizler', async () => {
    vi.useFakeTimers();
    const controller = new AbortController();
    const { fetcher } = setup(streamResponse([]));
    const api = createHttpApi({ baseUrl, fetch: fetcher, reconnectDelayMs: 10000 });
    const pending = api.subscribe('1', () => undefined, { signal: controller.signal });
    await vi.advanceTimersByTimeAsync(0);
    expect(vi.getTimerCount()).toBe(1);
    controller.abort();
    await expect(pending).resolves.toBeUndefined();
    expect(vi.getTimerCount()).toBe(0);
    expect(fetcher).toHaveBeenCalledOnce();
  });
});
