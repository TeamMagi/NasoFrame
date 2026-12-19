/** @jest-environment node */
import { LinkClient, MAX_CHUNK_SIZE } from '../../src/core/client';
import { UploadQueue, type QueueItem, type QueueSnapshot } from '../../src/core/uploadQueue';
import type { NativeResponse } from '../../src/core/transport';
import { DEVICE_ID, SHA256, TOKEN, UPLOAD_ID, deferred, failure, fakeSecrets, fakeTransport, offer, reply, uploadStatus } from './helpers';

const PATH = '/private/synthetic.jpg';
const NEXT_ID = '67'.repeat(16);
const INPUT = { path: PATH, kind: 'photo' as const, view: 'front' as const, capture_id: 'synthetic-capture' };
const QUEUE_FILE = 'upload-queue-v1.json';
interface SavedQueue { version: number; blocked: boolean; items: QueueItem[] }

describe('kalıcı yükleme kuyruğu', () => {
  beforeEach(() => { jest.useFakeTimers(); });
  afterEach(() => { jest.clearAllTimers(); jest.useRealTimers(); });

  function setup(size = 10, authorized = true) {
    const transport = fakeTransport();
    transport.fileSize.mockResolvedValue(size);
    transport.request.mockResolvedValue(reply(uploadStatus()));
    const client = new LinkClient(offer({ addrs: ['192.168.1.2'] }), transport, authorized ? TOKEN : undefined, authorized ? DEVICE_ID : undefined);
    const secrets = fakeSecrets();
    const queue = new UploadQueue(client, transport, secrets);
    return { transport, client, secrets, queue };
  }

  test('dosyaları sırayla ve en çok 4 MiB parçalarla gönderir; yüzde ve genel durumu bildirir', async () => {
    const size = MAX_CHUNK_SIZE + 3;
    const { transport, queue } = setup(size);
    const pending = deferred<NativeResponse>();
    transport.request.mockResolvedValueOnce(reply(uploadStatus())).mockResolvedValueOnce(reply(uploadStatus(0, 'active', NEXT_ID)));
    transport.uploadRange.mockReturnValueOnce(pending.promise)
      .mockResolvedValueOnce(reply(uploadStatus(size, 'complete')))
      .mockResolvedValueOnce(reply(uploadStatus(MAX_CHUNK_SIZE, 'active', NEXT_ID)))
      .mockResolvedValueOnce(reply(uploadStatus(size, 'complete', NEXT_ID)));
    const events: QueueSnapshot[] = [];
    queue.subscribe(event => { events.push(event); });
    await queue.enqueue(INPUT);
    await queue.enqueue({ ...INPUT, path: '/private/second.jpg', view: 'left_profile' });
    const running = queue.start();
    await jest.advanceTimersByTimeAsync(0);
    expect(transport.request).toHaveBeenCalledTimes(1);
    expect(transport.uploadRange).toHaveBeenCalledTimes(1);
    expect(transport.deleteFile).not.toHaveBeenCalled();
    pending.resolve(reply(uploadStatus(MAX_CHUNK_SIZE)));
    await running;
    expect(transport.uploadRange.mock.calls.map(call => call.slice(2, 5))).toEqual([
      [PATH, 0, MAX_CHUNK_SIZE], [PATH, MAX_CHUNK_SIZE, 3],
      ['/private/second.jpg', 0, MAX_CHUNK_SIZE], ['/private/second.jpg', MAX_CHUNK_SIZE, 3],
    ]);
    expect(transport.deleteFile.mock.calls).toEqual([[PATH], ['/private/second.jpg']]);
    expect(transport.deleteFile.mock.invocationCallOrder[0]).toBeLessThan(transport.request.mock.invocationCallOrder[1]);
    expect(events.some(event => event.items[0]?.percent === MAX_CHUNK_SIZE / size * 100)).toBe(true);
    expect(events.some(event => event.items[0]?.percent === 100)).toBe(true);
    expect(queue.snapshot).toMatchObject({ status: 'idle', items: [] });
    expect(JSON.parse((await transport.readAppFile(QUEUE_FILE))!) as SavedQueue).toEqual({ version: 1, blocked: false, items: [] });
    expect(secretsTokenInWrites(transport.writeAppFile.mock.calls)).toBe(false);
  });

  test('sunucunun bildirdiği daha küçük parça sınırına uyar', async () => {
    const { transport, queue } = setup();
    transport.request.mockResolvedValue(reply({ ...uploadStatus(), chunk_size: 4 }));
    transport.uploadRange.mockResolvedValueOnce(reply({ ...uploadStatus(4), chunk_size: 4 }))
      .mockResolvedValueOnce(reply({ ...uploadStatus(8), chunk_size: 4 }))
      .mockResolvedValueOnce(reply({ ...uploadStatus(10, 'complete'), chunk_size: 4 }));
    await queue.enqueue(INPUT);
    await queue.start();
    expect(transport.uploadRange.mock.calls.map(call => call.slice(3, 5))).toEqual([[0, 4], [4, 4], [8, 2]]);
    expect(queue.snapshot.items).toEqual([]);
  });

  test('ortada bağlantı kopunca bir saniye bekler ve GET ile sunucunun offset değerinden sürdürür', async () => {
    const { transport, queue } = setup();
    transport.request.mockResolvedValueOnce(reply({ ...uploadStatus(), chunk_size: 4 })).mockResolvedValueOnce(reply(uploadStatus(7)));
    transport.uploadRange.mockResolvedValueOnce(reply({ ...uploadStatus(4), chunk_size: 4 }))
      .mockRejectedValueOnce({ code: 'NETWORK' }).mockResolvedValueOnce(reply(uploadStatus(10, 'complete')));
    await queue.enqueue(INPUT);
    const running = queue.start();
    await jest.advanceTimersByTimeAsync(0);
    expect(queue.snapshot).toMatchObject({ status: 'waiting', items: [{ offset: 4, percent: 40 }] });
    expect(transport.deleteFile).not.toHaveBeenCalled();
    await jest.advanceTimersByTimeAsync(999);
    expect(transport.request).toHaveBeenCalledTimes(1);
    await jest.advanceTimersByTimeAsync(1);
    await running;
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(['POST', 'GET']);
    expect(transport.uploadRange.mock.calls.map(call => call.slice(3, 5))).toEqual([[0, 4], [4, 4], [7, 3]]);
    expect(transport.request.mock.invocationCallOrder[1]).toBeLessThan(transport.uploadRange.mock.invocationCallOrder[2]);
    expect(queue.snapshot).toMatchObject({ status: 'idle', items: [] });
  });

  test('yinelenen ağ hatalarında 1, 2, 4, 8, 16, 30, 30 saniye bekler', async () => {
    const { transport, queue } = setup();
    transport.request.mockResolvedValueOnce(reply(uploadStatus()));
    for (let i = 0; i < 6; i += 1) { transport.request.mockRejectedValueOnce({ code: 'NETWORK' }); }
    transport.request.mockResolvedValueOnce(reply(uploadStatus(6)));
    transport.uploadRange.mockRejectedValueOnce({ code: 'NETWORK' }).mockResolvedValueOnce(reply(uploadStatus(10, 'complete')));
    await queue.enqueue(INPUT);
    const running = queue.start();
    await jest.advanceTimersByTimeAsync(0);
    for (const [index, delay] of [1000, 2000, 4000, 8000, 16000, 30000, 30000].entries()) {
      expect(queue.snapshot.status).toBe('waiting');
      await jest.advanceTimersByTimeAsync(delay - 1);
      expect(transport.request).toHaveBeenCalledTimes(index + 1);
      await jest.advanceTimersByTimeAsync(1);
      expect(transport.request).toHaveBeenCalledTimes(index + 2);
    }
    await running;
    expect(transport.uploadRange.mock.calls.map(call => call.slice(3, 5))).toEqual([[0, 10], [6, 4]]);
    expect(queue.snapshot.status).toBe('idle');
  });

  test('uygulama yeniden başlayınca kalıcı kuyruktaki kimliği kullanır ve GET ile offset yeniler', async () => {
    const { transport, client, secrets, queue } = setup();
    transport.request.mockResolvedValueOnce(reply({ ...uploadStatus(), chunk_size: 4 }));
    transport.uploadRange.mockResolvedValueOnce(reply({ ...uploadStatus(4), chunk_size: 4 })).mockRejectedValueOnce({ code: 'NETWORK' });
    await queue.enqueue(INPUT);
    const firstRun = queue.start();
    await jest.advanceTimersByTimeAsync(0);
    expect(queue.snapshot.status).toBe('waiting');
    const saved = (await transport.readAppFile(QUEUE_FILE))!;
    expect(JSON.parse(saved) as SavedQueue).toMatchObject({ items: [{ upload_id: UPLOAD_ID, offset: 4, state: 'waiting', sha256: SHA256 }] });
    queue.stop();
    await firstRun;
    const restarted = new UploadQueue(client, transport, secrets);
    await restarted.initialize();
    expect(restarted.snapshot.items[0]).toMatchObject({ upload_id: UPLOAD_ID, offset: 4, state: 'queued' });
    transport.request.mockResolvedValueOnce(reply(uploadStatus(7)));
    transport.uploadRange.mockResolvedValueOnce(reply(uploadStatus(10, 'complete')));
    await restarted.start();
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(['POST', 'GET']);
    expect(transport.uploadRange.mock.calls[2]?.slice(3, 5)).toEqual([7, 3]);
    expect(transport.sha256File).toHaveBeenCalledTimes(1);
    expect(transport.fileSize).toHaveBeenCalledTimes(1);
    expect(restarted.snapshot.items).toEqual([]);
    expect(jest.getTimerCount()).toBe(0);
  });

  test('henüz create yapılmadan kapanan uygulama, kalıcı kuyruktan doğru metadata ile başlar', async () => {
    const { transport, client, secrets, queue } = setup();
    await queue.enqueue(INPUT);
    const restarted = new UploadQueue(client, transport, secrets);
    await restarted.start();
    expect(JSON.parse(transport.request.mock.calls[0][3]!)).toEqual({ schema_version: 1, capture_id: INPUT.capture_id, kind: 'photo', view: 'front', size: 10, sha256: SHA256 });
    expect(restarted.snapshot.items).toEqual([]);
  });

  test('complete durumunu dosya silmeden önce kalıcılaştırır ve silme bitmeden kuyruktan çıkarmaz', async () => {
    const { transport, queue } = setup();
    const deletion = deferred<boolean>();
    transport.deleteFile.mockReturnValueOnce(deletion.promise);
    await queue.enqueue(INPUT);
    const running = queue.start();
    await jest.advanceTimersByTimeAsync(0);
    expect(transport.deleteFile).toHaveBeenCalledWith(PATH);
    expect(queue.snapshot.items[0]).toMatchObject({ state: 'complete', offset: 10, percent: 100 });
    expect(JSON.parse((await transport.readAppFile(QUEUE_FILE))!) as SavedQueue).toMatchObject({ items: [{ state: 'complete', offset: 10 }] });
    deletion.resolve(true);
    await running;
    expect(queue.snapshot.items).toEqual([]);
  });

  test('silme sırasında kapanınca yeniden açılışta dosyayı temizler; tekrar yüklemez', async () => {
    const { transport, client, secrets, queue } = setup();
    transport.deleteFile.mockRejectedValueOnce({ code: 'IO' }).mockResolvedValueOnce(false);
    await queue.enqueue(INPUT);
    await queue.start();
    expect(queue.snapshot).toMatchObject({ status: 'error', error: 'storage', items: [{ state: 'complete' }] });
    const networkCalls = transport.request.mock.calls.length;
    const patchCalls = transport.uploadRange.mock.calls.length;
    const restarted = new UploadQueue(client, transport, secrets);
    await restarted.start();
    expect(transport.request).toHaveBeenCalledTimes(networkCalls);
    expect(transport.uploadRange).toHaveBeenCalledTimes(patchCalls);
    expect(transport.deleteFile).toHaveBeenCalledTimes(2);
    expect(restarted.snapshot).toMatchObject({ status: 'idle', items: [] });
  });

  test('create zaten complete döndürürse PATCH yapmadan yerel dosyayı siler', async () => {
    const { transport, queue } = setup();
    transport.request.mockResolvedValue(reply(uploadStatus(10, 'complete')));
    await queue.enqueue(INPUT);
    await queue.start();
    expect(transport.uploadRange).not.toHaveBeenCalled();
    expect(transport.deleteFile).toHaveBeenCalledWith(PATH);
    expect(queue.snapshot.items).toEqual([]);
  });

  test.each(['create', 'patch', 'refresh'])('%s yanıtı failed ise önce DELETE sonra bir kez yeniden oluşturur', async phase => {
    const { transport, queue } = setup();
    transport.request.mockResolvedValueOnce(reply(uploadStatus(phase === 'create' ? 10 : 0, phase === 'create' ? 'failed' : 'active')));
    if (phase === 'refresh') {
      transport.uploadRange.mockRejectedValueOnce({ code: 'NETWORK' });
      transport.request.mockResolvedValueOnce(reply(uploadStatus(10, 'failed')));
    } else if (phase === 'patch') {
      transport.uploadRange.mockResolvedValueOnce(reply(uploadStatus(10, 'failed')));
    }
    transport.request.mockResolvedValueOnce(reply(null, 204)).mockResolvedValueOnce(reply(uploadStatus(0, 'active', NEXT_ID)));
    transport.uploadRange.mockResolvedValueOnce(reply(uploadStatus(10, 'complete', NEXT_ID)));
    await queue.enqueue(INPUT);
    const running = queue.start();
    await jest.advanceTimersByTimeAsync(phase === 'refresh' ? 1000 : 0);
    await running;
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(phase === 'refresh' ? ['POST', 'GET', 'DELETE', 'POST'] : ['POST', 'DELETE', 'POST']);
    const creates = transport.request.mock.calls.filter(call => call[0] === 'POST');
    expect(creates[0][3]).toBe(creates[1][3]);
    expect(transport.uploadRange.mock.calls.at(-1)?.slice(2, 5)).toEqual([PATH, 0, 10]);
    expect(transport.deleteFile).toHaveBeenCalledTimes(1);
    expect(queue.snapshot).toMatchObject({ status: 'idle', items: [] });
  });

  test('ikinci failed sonucunda durur; yeniden başlatmak yeniden oluşturma sınırını aşmaz', async () => {
    const { transport, client, secrets, queue } = setup();
    transport.request.mockResolvedValueOnce(reply(uploadStatus())).mockResolvedValueOnce(reply(null, 204))
      .mockResolvedValueOnce(reply(uploadStatus(0, 'active', NEXT_ID)));
    transport.uploadRange.mockResolvedValueOnce(reply(uploadStatus(10, 'failed'))).mockResolvedValueOnce(reply(uploadStatus(10, 'failed', NEXT_ID)));
    await queue.enqueue(INPUT);
    await queue.start();
    expect(queue.snapshot).toMatchObject({ status: 'error', error: 'uploadFailed', items: [{ state: 'failed', restarts: 1 }] });
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(['POST', 'DELETE', 'POST']);
    expect(transport.deleteFile).not.toHaveBeenCalled();
    await queue.start();
    expect(queue.snapshot).toMatchObject({ status: 'error', error: 'uploadFailed' });
    const restarted = new UploadQueue(client, transport, secrets);
    await restarted.start();
    expect(restarted.snapshot).toMatchObject({ status: 'error', error: 'uploadFailed', items: [{ restarts: 1 }] });
    expect(transport.request).toHaveBeenCalledTimes(3);
  });

  test('kalıcı istek hatası yeniden açılışta aynı hata olarak gösterilir', async () => {
    const { transport, client, secrets, queue } = setup();
    transport.request.mockResolvedValueOnce(failure(400));
    await queue.enqueue(INPUT);
    await queue.start();
    expect(queue.snapshot).toMatchObject({ status: 'error', error: 'protocol', items: [{ state: 'failed' }] });
    const restarted = new UploadQueue(client, transport, secrets);
    await restarted.start();
    expect(restarted.snapshot).toMatchObject({ status: 'error', error: 'protocol' });
    expect(transport.request).toHaveBeenCalledTimes(1);
    expect(transport.deleteFile).not.toHaveBeenCalled();
  });

  test.each([500, 503, 507])('HTTP %s oluşturma hatası üstel beklemeyle yeniden denenir', async status => {
    const { transport, queue } = setup();
    transport.request.mockResolvedValueOnce(failure(status, false)).mockResolvedValueOnce(failure(status, false))
      .mockResolvedValueOnce(reply(uploadStatus()));
    await queue.enqueue(INPUT);
    const running = queue.start();
    await jest.advanceTimersByTimeAsync(0);
    for (const [index, delay] of [1000, 2000].entries()) {
      expect(queue.snapshot).toMatchObject({ status: 'waiting', items: [{ state: 'waiting' }] });
      expect(transport.deleteFile).not.toHaveBeenCalled();
      await jest.advanceTimersByTimeAsync(delay - 1);
      expect(transport.request).toHaveBeenCalledTimes(index + 1);
      await jest.advanceTimersByTimeAsync(1);
    }
    await running;
    expect(transport.request).toHaveBeenCalledTimes(3);
    expect(transport.deleteFile).toHaveBeenCalledTimes(1);
    expect(queue.snapshot).toMatchObject({ status: 'idle', items: [] });
  });

  test.each([500, 503, 507])('HTTP %s parça ve durum sorgusu hatalarından sonra GET ile sürdürür', async status => {
    const { transport, queue } = setup();
    transport.request.mockResolvedValueOnce(reply(uploadStatus())).mockResolvedValueOnce(failure(status, false))
      .mockResolvedValueOnce(reply(uploadStatus(6)));
    transport.uploadRange.mockResolvedValueOnce(failure(status, false)).mockResolvedValueOnce(reply(uploadStatus(10, 'complete')));
    await queue.enqueue(INPUT);
    const running = queue.start();
    await jest.advanceTimersByTimeAsync(0);
    expect(queue.snapshot.status).toBe('waiting');
    await jest.advanceTimersByTimeAsync(1000);
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(['POST', 'GET']);
    expect(queue.snapshot.status).toBe('waiting');
    await jest.advanceTimersByTimeAsync(1999);
    expect(transport.request).toHaveBeenCalledTimes(2);
    expect(transport.deleteFile).not.toHaveBeenCalled();
    await jest.advanceTimersByTimeAsync(1);
    await running;
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(['POST', 'GET', 'GET']);
    expect(transport.uploadRange.mock.calls.map(call => call.slice(3, 5))).toEqual([[0, 10], [6, 4]]);
    expect(queue.snapshot).toMatchObject({ status: 'idle', items: [] });
  });

  test('507 için Retry-After bekleme süresine uyar', async () => {
    const { transport, queue } = setup();
    const response = failure(507, false);
    response.headers['Retry-After'] = '60';
    transport.request.mockResolvedValueOnce(response).mockResolvedValueOnce(reply(uploadStatus()));
    await queue.enqueue(INPUT);
    const running = queue.start();
    await jest.advanceTimersByTimeAsync(59_999);
    expect(transport.request).toHaveBeenCalledTimes(1);
    expect(transport.deleteFile).not.toHaveBeenCalled();
    await jest.advanceTimersByTimeAsync(1);
    await running;
    expect(queue.snapshot.items).toEqual([]);
  });

  test('kalıcı hata kalan dosyaları tıkamaz; abonelik başarısız öğeyi saklar', async () => {
    const { transport, queue } = setup();
    const events: QueueSnapshot[] = [];
    queue.subscribe(event => { events.push(event); });
    transport.request.mockResolvedValueOnce(failure(400)).mockResolvedValueOnce(reply(uploadStatus(0, 'active', NEXT_ID)));
    transport.uploadRange.mockResolvedValueOnce(reply(uploadStatus(10, 'complete', NEXT_ID)));
    const failed = await queue.enqueue(INPUT);
    await queue.enqueue({ ...INPUT, path: '/private/second.jpg' });
    await queue.start();
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(['POST', 'POST']);
    expect(transport.uploadRange.mock.calls[0]?.slice(2, 5)).toEqual(['/private/second.jpg', 0, 10]);
    expect(transport.deleteFile.mock.calls).toEqual([['/private/second.jpg']]);
    expect(queue.snapshot).toMatchObject({ status: 'error', error: 'protocol', items: [{ id: failed.id, state: 'failed', error: 'protocol' }] });
    expect(queue.snapshot.items).toHaveLength(1);
    expect(events.some(event => event.items[0]?.state === 'failed' && event.items[1]?.state === 'uploading')).toBe(true);
    await queue.start();
    expect(transport.request).toHaveBeenCalledTimes(2);
  });

  test('yeniden açılışta da failed öğeyi atlayıp sonraki öğeyi gönderir', async () => {
    const { transport, client, secrets, queue } = setup();
    await queue.enqueue(INPUT);
    await queue.enqueue({ ...INPUT, path: '/private/second.jpg' });
    const saved = JSON.parse((await transport.readAppFile(QUEUE_FILE))!) as SavedQueue;
    saved.items[0].state = 'failed';
    saved.items[0].error = 'protocol';
    await transport.writeAppFile(QUEUE_FILE, JSON.stringify(saved));
    const restarted = new UploadQueue(client, transport, secrets);
    await restarted.start();
    expect(transport.request).toHaveBeenCalledTimes(1);
    expect(transport.uploadRange.mock.calls[0]?.[2]).toBe('/private/second.jpg');
    expect(transport.deleteFile.mock.calls).toEqual([['/private/second.jpg']]);
    expect(restarted.snapshot.items).toMatchObject([{ id: saved.items[0].id, state: 'failed', error: 'protocol' }]);
  });

  test('retryFailed(id) yalnız seçilen hatayı, parametresiz çağrı tüm hataları yeniden kuyruğa alır', async () => {
    const { transport, queue } = setup();
    transport.request.mockResolvedValue(failure(400));
    const first = await queue.enqueue(INPUT);
    const second = await queue.enqueue({ ...INPUT, path: '/private/second.jpg' });
    const third = await queue.enqueue({ ...INPUT, path: '/private/third.jpg' });
    await queue.start();
    expect(queue.snapshot.items.map(item => item.state)).toEqual(['failed', 'failed', 'failed']);
    await queue.retryFailed(second.id);
    expect(queue.snapshot.items.map(item => [item.id, item.state])).toEqual([[first.id, 'failed'], [second.id, 'queued'], [third.id, 'failed']]);
    expect(queue.snapshot.items[1].error).toBeUndefined();
    await queue.retryFailed();
    expect(queue.snapshot.items.map(item => item.state)).toEqual(['queued', 'queued', 'queued']);
    const saved = JSON.parse((await transport.readAppFile(QUEUE_FILE))!) as SavedQueue;
    expect(saved.items.map(item => item.state)).toEqual(['queued', 'queued', 'queued']);
    expect(transport.request).toHaveBeenCalledTimes(3);
    expect(transport.deleteFile).not.toHaveBeenCalled();
  });

  test('açık yeniden deneme sunucudaki failed kaydı DELETE ile temizler ve otomatik deneme sınırını yeniler', async () => {
    const { transport, client, secrets, queue } = setup();
    transport.request.mockResolvedValueOnce(reply(uploadStatus(10, 'failed'))).mockResolvedValueOnce(reply(null, 204))
      .mockResolvedValueOnce(reply(uploadStatus(10, 'failed', NEXT_ID)));
    const item = await queue.enqueue(INPUT);
    await queue.start();
    expect(queue.snapshot.items[0]).toMatchObject({ state: 'failed', restarts: 1, upload_id: NEXT_ID });
    await queue.retryFailed(item.id);
    expect(queue.snapshot.items[0]).toMatchObject({ state: 'queued', restarts: 0, recreate: true, upload_id: NEXT_ID });
    const restarted = new UploadQueue(client, transport, secrets);
    transport.request.mockResolvedValueOnce(reply(null, 204)).mockResolvedValueOnce(reply(uploadStatus(10, 'failed')))
      .mockResolvedValueOnce(reply(null, 204)).mockResolvedValueOnce(reply(uploadStatus(0, 'active', NEXT_ID)));
    transport.uploadRange.mockResolvedValueOnce(reply(uploadStatus(10, 'complete', NEXT_ID)));
    await restarted.start();
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(['POST', 'DELETE', 'POST', 'DELETE', 'POST', 'DELETE', 'POST']);
    expect(transport.request.mock.calls[3][1]).toContain(`/uploads/${NEXT_ID}`);
    expect(transport.deleteFile.mock.calls).toEqual([[PATH]]);
    expect(restarted.snapshot).toMatchObject({ status: 'idle', items: [] });
  });

  test('retryFailed depo yazımı başarısızsa kalıcı hatayı bellekte de korur', async () => {
    const { transport, queue } = setup();
    transport.request.mockResolvedValueOnce(failure(400));
    const item = await queue.enqueue(INPUT);
    await queue.start();
    const previous = queue.snapshot;
    transport.writeAppFile.mockRejectedValueOnce({ code: 'IO' });
    await expect(queue.retryFailed(item.id)).rejects.toThrow();
    expect(queue.snapshot).toEqual(previous);
    expect(transport.request).toHaveBeenCalledTimes(1);
  });

  test('discard yerel dosyayı siler; henüz sunucuda açılmamış öğe için DELETE göndermez', async () => {
    const { transport, queue } = setup();
    const item = await queue.enqueue(INPUT);
    await queue.discard(item.id);
    await queue.discard(item.id);
    expect(transport.deleteFile.mock.calls).toEqual([[PATH]]);
    expect(transport.request).not.toHaveBeenCalled();
    expect(queue.snapshot).toMatchObject({ status: 'idle', items: [] });
    expect(JSON.parse((await transport.readAppFile(QUEUE_FILE))!) as SavedQueue).toMatchObject({ items: [] });
  });

  test.each([204, 404])('discard yarım yüklemeyi DELETE ile temizler; HTTP %s sonrasında yerel dosyayı siler', async status => {
    const { transport, queue } = setup();
    transport.uploadRange.mockResolvedValueOnce(failure(400));
    const item = await queue.enqueue(INPUT);
    await queue.start();
    expect(queue.snapshot.items[0]).toMatchObject({ state: 'failed', upload_id: UPLOAD_ID });
    transport.request.mockResolvedValueOnce(status === 204 ? reply(null, 204) : failure(404));
    await queue.discard(item.id);
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(['POST', 'DELETE']);
    expect(transport.request.mock.calls[1][1]).toContain(`/uploads/${UPLOAD_ID}`);
    expect(transport.request.mock.invocationCallOrder[1]).toBeLessThan(transport.deleteFile.mock.invocationCallOrder[0]);
    expect(transport.deleteFile.mock.calls).toEqual([[PATH]]);
    expect(queue.snapshot.items).toEqual([]);
  });

  test('discard sunucu temizliği başarısızsa öğe ve dosyayı korur', async () => {
    const { transport, queue } = setup();
    transport.uploadRange.mockResolvedValueOnce(failure(400));
    const item = await queue.enqueue(INPUT);
    await queue.start();
    transport.request.mockResolvedValueOnce(failure(503));
    await expect(queue.discard(item.id)).rejects.toMatchObject({ kind: 'server', retryable: true });
    expect(queue.snapshot.items).toMatchObject([{ id: item.id, state: 'failed' }]);
    expect(transport.deleteFile).not.toHaveBeenCalled();
  });

  test('discard teslim edilmiş yüklemeyi sunucudan silmez; yalnız yerel temizliği tamamlar', async () => {
    const { transport, queue } = setup();
    transport.deleteFile.mockRejectedValueOnce({ code: 'IO' }).mockResolvedValueOnce(true);
    const item = await queue.enqueue(INPUT);
    await queue.start();
    expect(queue.snapshot.items[0].state).toBe('complete');
    await queue.discard(item.id);
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(['POST']);
    expect(transport.deleteFile.mock.calls).toEqual([[PATH], [PATH]]);
    expect(queue.snapshot).toMatchObject({ status: 'idle', items: [] });
  });

  test('discard devam eden parçayı bekler, sonra yüklemeyi siler ve kalan öğeyi korur', async () => {
    const { transport, queue } = setup();
    const pending = deferred<NativeResponse>();
    transport.request.mockResolvedValueOnce(reply({ ...uploadStatus(), chunk_size: 4 }));
    transport.uploadRange.mockReturnValueOnce(pending.promise);
    const item = await queue.enqueue(INPUT);
    const second = await queue.enqueue({ ...INPUT, path: '/private/second.jpg' });
    const running = queue.start();
    await jest.advanceTimersByTimeAsync(0);
    const discarding = queue.discard(item.id);
    await jest.advanceTimersByTimeAsync(0);
    expect(transport.deleteFile).not.toHaveBeenCalled();
    pending.resolve(reply({ ...uploadStatus(4), chunk_size: 4 }));
    transport.request.mockResolvedValueOnce(reply(null, 204));
    await discarding;
    await running;
    expect(transport.uploadRange).toHaveBeenCalledTimes(1);
    expect(transport.request.mock.calls.map(call => call[0])).toEqual(['POST', 'DELETE']);
    expect(transport.deleteFile.mock.calls).toEqual([[PATH]]);
    expect(queue.snapshot).toMatchObject({ status: 'paused', items: [{ id: second.id, state: 'queued' }] });
    await queue.start();
    expect(queue.snapshot.items).toEqual([]);
  });

  test('PATCH 409 güncel Status offset değerinden sürer ve dosyayı erken silmez', async () => {
    const { transport, queue } = setup();
    transport.uploadRange.mockResolvedValueOnce(reply(uploadStatus(7), 409)).mockResolvedValueOnce(reply(uploadStatus(10, 'complete')));
    await queue.enqueue(INPUT);
    await queue.start();
    expect(transport.uploadRange.mock.calls.map(call => call.slice(3, 5))).toEqual([[0, 10], [7, 3]]);
    expect(transport.deleteFile).toHaveBeenCalledTimes(1);
    expect(queue.snapshot.items).toEqual([]);
  });

  test.each(['unauthorized', 'revoked'])('%s kuyruğu kalıcı olarak durdurur ve eşleştirmeyi siler', async kind => {
    const { transport, client, secrets, queue } = setup(10, kind !== 'unauthorized');
    if (kind === 'revoked') { transport.uploadRange.mockResolvedValue(failure(401)); }
    await queue.enqueue(INPUT);
    await queue.enqueue({ ...INPUT, path: '/private/second.jpg' });
    await queue.start();
    expect(queue.snapshot).toMatchObject({ status: 'blocked', error: kind });
    expect(queue.snapshot.items).toHaveLength(2);
    expect(secrets.clear).toHaveBeenCalledTimes(1);
    expect(transport.deleteFile).not.toHaveBeenCalled();
    const requestCalls = transport.request.mock.calls.length;
    const patchCalls = transport.uploadRange.mock.calls.length;
    await expect(client.me()).rejects.toMatchObject({ kind: 'unauthorized' });
    await queue.start();
    const restarted = new UploadQueue(client, transport, secrets);
    await restarted.start();
    expect(restarted.snapshot.status).toBe('blocked');
    expect(transport.request).toHaveBeenCalledTimes(requestCalls);
    expect(transport.uploadRange).toHaveBeenCalledTimes(patchCalls);
    expect(JSON.parse((await transport.readAppFile(QUEUE_FILE))!) as SavedQueue).toMatchObject({ blocked: true });
    expect(jest.getTimerCount()).toBe(0);
  });

  test('bekleme sırasında stop zamanlayıcıyı keser ve yeni ağ isteği başlatmaz', async () => {
    const { transport, queue } = setup();
    transport.uploadRange.mockRejectedValue({ code: 'NETWORK' });
    await queue.enqueue(INPUT);
    const running = queue.start();
    await jest.advanceTimersByTimeAsync(0);
    expect(queue.snapshot.status).toBe('waiting');
    queue.stop();
    await running;
    await jest.advanceTimersByTimeAsync(60_000);
    expect(queue.snapshot.status).toBe('paused');
    expect(transport.request).toHaveBeenCalledTimes(1);
    expect(transport.uploadRange).toHaveBeenCalledTimes(1);
    expect(transport.deleteFile).not.toHaveBeenCalled();
    expect(jest.getTimerCount()).toBe(0);
  });

  test('bozuk kalıcı JSON ile ağ veya dosya silme işlemi başlatmaz', async () => {
    const { transport, queue } = setup();
    transport.readAppFile.mockResolvedValue('{bozuk');
    await expect(queue.start()).rejects.toMatchObject({ kind: 'protocol' });
    expect(transport.request).not.toHaveBeenCalled();
    expect(transport.deleteFile).not.toHaveBeenCalled();
  });
});

function secretsTokenInWrites(calls: Array<[string, string]>): boolean {
  return calls.some(([, text]) => text.includes(TOKEN));
}
