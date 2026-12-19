/** @jest-environment node */
import { LinkClient, LinkError, MAX_CHUNK_SIZE } from '../../src/core/client';
import { DEVICE_ID, SHA256, TOKEN, UPLOAD_ID, device, failure, fakeTransport, offer, reply, uploadStatus } from './helpers';

describe('LinkClient', () => {
  test('pair ve me tam protokol gövdesi ve başlıklarla çağrılır', async () => {
    const transport = fakeTransport();
    const qr = offer();
    transport.request.mockResolvedValueOnce(reply({ ...device(), token: TOKEN })).mockResolvedValueOnce(reply(device('active')));
    const client = new LinkClient(qr, transport);
    await expect(client.pair(' Klinik telefonu ', 'android')).resolves.toEqual({ ...device(), token: TOKEN });
    expect(transport.request).toHaveBeenNthCalledWith(1, 'POST', 'https://192.168.1.2:47821/link/v1/pair',
      { Accept: 'application/json', 'Content-Type': 'application/json' },
      JSON.stringify({ code: qr.code, device_name: 'Klinik telefonu', platform: 'android', kind: 'phone' }), qr.spki, 15000);
    await expect(client.me()).resolves.toEqual(device('active'));
    expect(transport.request).toHaveBeenNthCalledWith(2, 'GET', 'https://192.168.1.2:47821/link/v1/me',
      { Accept: 'application/json', Authorization: `Bearer ${TOKEN}` }, null, qr.spki, 15000);
  });

  test('create, get, patch ve delete tam protokol biçimini kullanır', async () => {
    const transport = fakeTransport();
    const qr = offer();
    const client = new LinkClient(qr, transport, TOKEN, DEVICE_ID);
    const input = { capture_id: 'cap-1', kind: 'photo' as const, view: 'front' as const, size: 10, sha256: SHA256 };
    transport.request.mockResolvedValueOnce(reply(uploadStatus())).mockResolvedValueOnce(reply(uploadStatus(3)))
      .mockResolvedValueOnce(reply(null, 204));
    await expect(client.createUpload(input)).resolves.toEqual(uploadStatus());
    expect(transport.request.mock.calls[0]).toEqual(['POST', 'https://192.168.1.2:47821/link/v1/uploads',
      { Accept: 'application/json', Authorization: `Bearer ${TOKEN}`, 'Content-Type': 'application/json' },
      JSON.stringify({ schema_version: 1, ...input }), qr.spki, 15000]);
    await expect(client.getUpload(UPLOAD_ID)).resolves.toEqual(uploadStatus(3));
    expect(transport.request.mock.calls[1]?.slice(0, 2)).toEqual(['GET', `https://192.168.1.2:47821/link/v1/uploads/${UPLOAD_ID}`]);
    await expect(client.patch(UPLOAD_ID, '/private/test.jpg', 3, 7)).resolves.toEqual(uploadStatus(10, 'complete'));
    expect(transport.uploadRange).toHaveBeenCalledWith(`https://192.168.1.2:47821/link/v1/uploads/${UPLOAD_ID}`,
      { Accept: 'application/json', Authorization: `Bearer ${TOKEN}`, 'Content-Type': 'application/octet-stream', 'Content-Length': '7', 'Upload-Offset': '3' },
      '/private/test.jpg', 3, 7, qr.spki, 70000);
    await expect(client.deleteUpload(UPLOAD_ID)).resolves.toBeUndefined();
    expect(transport.request.mock.calls[2]?.slice(0, 2)).toEqual(['DELETE', `https://192.168.1.2:47821/link/v1/uploads/${UPLOAD_ID}`]);
  });

  test('adresleri sırayla dener ve bağlanan adresi sonraki istekte ilk kullanır', async () => {
    const transport = fakeTransport();
    transport.request.mockRejectedValueOnce({ code: 'NETWORK' });
    const client = new LinkClient(offer(), transport, TOKEN);
    await client.me();
    await client.me();
    expect(transport.request.mock.calls.map(call => call[1])).toEqual([
      'https://192.168.1.2:47821/link/v1/me', 'https://10.0.0.2:47821/link/v1/me', 'https://10.0.0.2:47821/link/v1/me',
    ]);
    expect(client.connectedAddress).toBe('10.0.0.2');
  });

  test('hatırlanan adres de düşerse diğerini dener', async () => {
    const transport = fakeTransport();
    const client = new LinkClient(offer(), transport, TOKEN);
    await client.me();
    transport.request.mockRejectedValueOnce({ code: 'NETWORK' });
    await client.me();
    expect(client.connectedAddress).toBe('10.0.0.2');
  });

  test('pair zaman aşımında tek kullanımlık kodu başka adrese yeniden göndermez', async () => {
    const transport = fakeTransport();
    transport.request.mockRejectedValueOnce({ code: 'TIMEOUT' }).mockResolvedValueOnce(reply({ ...device(), token: TOKEN }));
    const client = new LinkClient(offer(), transport);
    await expect(client.pair('Telefon', 'ios')).rejects.toMatchObject({ kind: 'timeout' });
    expect(transport.request).toHaveBeenCalledTimes(1);
    await expect(client.me()).rejects.toMatchObject({ kind: 'unauthorized' });
  });

  test('pair yalnız bağlantı kurulamadığında sonraki adresi dener', async () => {
    const transport = fakeTransport();
    transport.request.mockRejectedValueOnce({ code: 'NETWORK' }).mockResolvedValueOnce(reply({ ...device(), token: TOKEN }));
    await expect(new LinkClient(offer(), transport).pair('Telefon', 'android')).resolves.toEqual({ ...device(), token: TOKEN });
    expect(transport.request.mock.calls.map(call => call[1])).toEqual([
      'https://192.168.1.2:47821/link/v1/pair', 'https://10.0.0.2:47821/link/v1/pair',
    ]);
  });

  test('pair HTTP zaman aşımında da başka adrese geçmez', async () => {
    const transport = fakeTransport();
    transport.request.mockResolvedValueOnce(failure(408));
    await expect(new LinkClient(offer(), transport).pair('Telefon', 'ios')).rejects.toMatchObject({ kind: 'timeout', status: 408 });
    expect(transport.request).toHaveBeenCalledTimes(1);
  });

  test('bütün adresler düşerse ağ hatası verir', async () => {
    const transport = fakeTransport();
    transport.request.mockRejectedValue({ code: 'NETWORK', message: 'gizli veri' });
    const client = new LinkClient(offer(), transport, TOKEN);
    await expect(client.me()).rejects.toMatchObject({ kind: 'network', retryable: true });
    expect(transport.request).toHaveBeenCalledTimes(2);
    expect(client.connectedAddress).toBeUndefined();
  });

  test('IPv6 adresini köşeli parantezle URL içine alır', async () => {
    const transport = fakeTransport();
    await new LinkClient(offer({ addrs: ['fd00::1'] }), transport, TOKEN).me();
    expect(transport.request.mock.calls[0]?.[1]).toBe('https://[fd00::1]:47821/link/v1/me');
  });

  test.each([
    ['PIN_MISMATCH', 'pin', false], ['TIMEOUT', 'timeout', true], ['IO', 'protocol', false], ['INVALID_ARGUMENT', 'protocol', false],
  ])('native hata eşlemesi %s', async (code, kind, retryable) => {
    const transport = fakeTransport();
    transport.request.mockRejectedValue({ code });
    await expect(new LinkClient(offer(), transport, TOKEN).me()).rejects.toMatchObject({ kind, retryable });
    if (code === 'PIN_MISMATCH') { expect(transport.request).toHaveBeenCalledTimes(1); }
  });

  test.each([[401, 'revoked'], [403, 'rejected'], [409, 'conflict'], [507, 'quota'], [408, 'timeout'], [429, 'quota'], [500, 'server'], [404, 'protocol']])('HTTP %s kod yerine HTTP durumundan eşlenir', async (status, kind) => {
    const transport = fakeTransport();
    transport.request.mockResolvedValue(failure(Number(status)));
    await expect(new LinkClient(offer(), transport, TOKEN).getUpload(UPLOAD_ID)).rejects.toMatchObject({ status, kind, retryable: Number(status) >= 500 || status === 408 || status === 429 });
  });

  test.each([500, 502, 503, 504, 507])('HTTP %s gövdede retryable false olsa da geçicidir', async status => {
    const transport = fakeTransport();
    transport.request.mockResolvedValue(failure(status, false));
    await expect(new LinkClient(offer(), transport, TOKEN).getUpload(UPLOAD_ID)).rejects.toMatchObject({
      status, retryable: true, info: { retryable: false }, kind: status === 507 ? 'quota' : 'server',
    });
  });

  test('pair 401 yetkisizdir; iptal edilmiş cihaz anlamına gelmez', async () => {
    const transport = fakeTransport();
    transport.request.mockResolvedValue(failure(401));
    await expect(new LinkClient(offer(), transport).pair('Telefon', 'ios')).rejects.toMatchObject({ kind: 'unauthorized', status: 401 });
  });

  test('PATCH 409 ErrorInfo yerine Status taşır', async () => {
    const transport = fakeTransport();
    transport.uploadRange.mockResolvedValue(reply(uploadStatus(7), 409));
    await expect(new LinkClient(offer(), transport, TOKEN).patch(UPLOAD_ID, '/private/test.jpg', 0, 7)).rejects.toMatchObject({ kind: 'conflict', status: 409, uploadStatus: uploadStatus(7) });
  });

  test('PATCH 409 bozuk durum veya başka yükleme kimliği içeremez', async () => {
    const transport = fakeTransport();
    const client = new LinkClient(offer(), transport, TOKEN);
    transport.uploadRange.mockResolvedValueOnce(failure(409)).mockResolvedValueOnce(reply(uploadStatus(1, 'active', '99'.repeat(16)), 409));
    await expect(client.patch(UPLOAD_ID, '/private/test.jpg', 0, 1)).rejects.toMatchObject({ kind: 'protocol' });
    await expect(client.patch(UPLOAD_ID, '/private/test.jpg', 0, 1)).rejects.toMatchObject({ kind: 'protocol' });
  });

  test('Retry-After ve ErrorInfo korunur', async () => {
    const transport = fakeTransport();
    const response = failure(429);
    response.headers['Retry-After'] = '60';
    transport.request.mockResolvedValue(response);
    await expect(new LinkClient(offer(), transport, TOKEN).me()).rejects.toMatchObject({ kind: 'quota', retryAfterMs: 60000, info: { code: 'invalid_input', retryable: true } });
  });

  test('bozuk veya kimliği uyuşmayan yanıtlar protokol hatasıdır', async () => {
    const transport = fakeTransport();
    const client = new LinkClient(offer(), transport, TOKEN, DEVICE_ID);
    for (const body of ['{', '{}', JSON.stringify({ ...device(), server_id: 'ff'.repeat(16) }), JSON.stringify({ ...device(), device_id: 'ff'.repeat(16) })]) {
      transport.request.mockResolvedValue({ status: 200, body, headers: {} });
      await expect(client.me()).rejects.toBeInstanceOf(LinkError);
    }
  });

  test('belirteç olmadan korumalı istek ve geçersiz parça gönderilmez', async () => {
    const transport = fakeTransport();
    const client = new LinkClient(offer(), transport);
    await expect(client.me()).rejects.toMatchObject({ kind: 'unauthorized' });
    expect(transport.request).not.toHaveBeenCalled();
    client.setCredentials(TOKEN);
    await expect(client.patch(UPLOAD_ID, '/test', 0, MAX_CHUNK_SIZE + 1)).rejects.toMatchObject({ kind: 'protocol' });
    expect(transport.uploadRange).not.toHaveBeenCalled();
  });
});
