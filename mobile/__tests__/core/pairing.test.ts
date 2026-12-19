/** @jest-environment node */
import { PairingMachine, type PairingState, type StoredPairingInfo } from '../../src/core/pairing';
import { DEVICE_ID, TOKEN, deferred, device, failure, fakeSecrets, fakeTransport, offer, offerText, reply } from './helpers';
import type { NativeResponse } from '../../src/core/transport';

describe('telefon eşleştirmesi', () => {
  beforeEach(() => { jest.useFakeTimers(); jest.setSystemTime(new Date('2026-12-19T10:00:00Z')); });
  afterEach(() => { jest.clearAllTimers(); jest.useRealTimers(); });

  function setup() {
    const transport = fakeTransport();
    const secrets = fakeSecrets();
    const machine = new PairingMachine(transport, secrets);
    transport.request.mockResolvedValueOnce(reply({ ...device(), token: TOKEN }));
    return { transport, secrets, machine };
  }

  test('iki saniyede bir yoklar; onaydan sonra yalnız bağlantı ve kimlik bilgisini saklar', async () => {
    const { transport, secrets, machine } = setup();
    const qr = offer();
    const states: string[] = [];
    machine.subscribe(state => { states.push(state.status); });
    transport.request.mockResolvedValueOnce(reply(device())).mockResolvedValueOnce(reply(device('active')));
    const running = machine.run(offerText(qr), 'Klinik telefonu', 'android');
    await jest.advanceTimersByTimeAsync(0);
    expect(machine.snapshot).toEqual({ status: 'waiting', expiresAt: Math.floor(Date.now() / 1000) + 600 });
    expect(secrets.save).not.toHaveBeenCalled();
    await jest.advanceTimersByTimeAsync(1999);
    expect(transport.request).toHaveBeenCalledTimes(1);
    await jest.advanceTimersByTimeAsync(1);
    expect(transport.request).toHaveBeenCalledTimes(2);
    expect(machine.snapshot.status).toBe('waiting');
    await jest.advanceTimersByTimeAsync(2000);
    const info: StoredPairingInfo = { id: qr.id, addrs: qr.addrs, port: qr.port, spki: qr.spki, device_id: DEVICE_ID, token: TOKEN };
    const { token: _token, ...summary } = info;
    await expect(running).resolves.toEqual({ status: 'paired', info: summary });
    expect(secrets.save).toHaveBeenCalledTimes(1);
    expect(await secrets.load()).toEqual(info);
    expect(machine.client).not.toBeNull();
    expect(states).toEqual(['idle', 'pairing', 'waiting', 'paired']);
    expect(jest.getTimerCount()).toBe(0);
  });

  test.each([401, 403])('onay yoklamasında HTTP %s gelince reddedilir ve kayıt yapılmaz', async status => {
    const { transport, secrets, machine } = setup();
    transport.request.mockResolvedValueOnce(failure(status));
    const running = machine.run(offerText(), 'Telefon', 'ios');
    await jest.advanceTimersByTimeAsync(2000);
    await expect(running).resolves.toEqual({ status: 'rejected' });
    expect(machine.client).toBeNull();
    expect(secrets.save).not.toHaveBeenCalled();
    await jest.advanceTimersByTimeAsync(10_000);
    expect(transport.request).toHaveBeenCalledTimes(2);
    expect(jest.getTimerCount()).toBe(0);
  });

  test('QR süresi dolsa da onayı 10 dakika yoklar; pending ise durur', async () => {
    const { transport, secrets, machine } = setup();
    const running = machine.run(offerText(offer({ exp: Math.floor(Date.now() / 1000) + 5 })), 'Telefon', 'ios');
    await jest.advanceTimersByTimeAsync(599_999);
    expect(machine.snapshot.status).toBe('waiting');
    expect(transport.request).toHaveBeenCalledTimes(300);
    await jest.advanceTimersByTimeAsync(1);
    await expect(running).resolves.toEqual({ status: 'expired' });
    await jest.advanceTimersByTimeAsync(10_000);
    expect(transport.request).toHaveBeenCalledTimes(301);
    expect(secrets.save).not.toHaveBeenCalled();
    expect(jest.getTimerCount()).toBe(0);
  });

  test('pair başlamışsa QR süresi geciken yanıtı veya onay yoklamasını iptal etmez', async () => {
    const { transport, secrets, machine } = setup();
    const pending = deferred<NativeResponse>();
    transport.request.mockReset().mockReturnValueOnce(pending.promise).mockResolvedValue(reply(device('active')));
    const running = machine.run(offerText(offer({ exp: Math.floor(Date.now() / 1000) + 3 })), 'Telefon', 'ios');
    await jest.advanceTimersByTimeAsync(3000);
    expect(machine.snapshot.status).toBe('pairing');
    pending.resolve(reply({ ...device(), token: TOKEN }));
    await jest.advanceTimersByTimeAsync(0);
    expect(machine.snapshot).toEqual({ status: 'waiting', expiresAt: Math.floor(Date.now() / 1000) + 600 });
    expect(secrets.save).not.toHaveBeenCalled();
    await jest.advanceTimersByTimeAsync(2000);
    await expect(running).resolves.toMatchObject({ status: 'paired' });
    expect(secrets.save).toHaveBeenCalledTimes(1);
  });

  test('son yoklamada active yanıtını süre dolumundan önce değerlendirir', async () => {
    const { transport, machine } = setup();
    transport.request.mockResolvedValue(reply(device()));
    const running = machine.run(offerText(), 'Telefon', 'android');
    await jest.advanceTimersByTimeAsync(598_000);
    const pending = deferred<NativeResponse>();
    transport.request.mockReturnValueOnce(pending.promise);
    await jest.advanceTimersByTimeAsync(2000);
    pending.resolve(reply(device('active')));
    await expect(running).resolves.toMatchObject({ status: 'paired' });
    expect(jest.getTimerCount()).toBe(0);
  });

  test('kesintisiz ağ hataları onay ömrünü uzatmaz', async () => {
    const { transport, secrets, machine } = setup();
    transport.request.mockRejectedValue({ code: 'TIMEOUT' });
    const running = machine.run(offerText(), 'Telefon', 'android');
    await jest.advanceTimersByTimeAsync(600_000);
    await expect(running).resolves.toEqual({ status: 'expired' });
    expect(secrets.save).not.toHaveBeenCalled();
    expect(jest.getTimerCount()).toBe(0);
  });

  test('abonelik ve snapshot kod veya belirteç içermez; istemci kimlik doğrulamayı sürdürür', async () => {
    const { transport, secrets, machine } = setup();
    const qr = offer();
    const states: PairingState[] = [];
    machine.subscribe(state => { states.push(state); });
    transport.request.mockResolvedValueOnce(reply(device('active'))).mockResolvedValue(reply(device('active')));
    const running = machine.run(offerText(qr), 'Telefon', 'android');
    await jest.advanceTimersByTimeAsync(2000);
    await running;
    expect(states.find(state => state.status === 'pairing')).toEqual({ status: 'pairing', offer: {
      v: qr.v, id: qr.id, addrs: qr.addrs, port: qr.port, spki: qr.spki, exp: qr.exp,
    } });
    for (const state of [...states, machine.snapshot]) {
      expect(JSON.stringify(state)).not.toContain(qr.code);
      expect(JSON.stringify(state)).not.toContain(TOKEN);
    }
    expect(await secrets.load()).toMatchObject({ token: TOKEN });
    await machine.client!.me();
    expect(transport.request.mock.calls.at(-1)?.[2].Authorization).toBe(`Bearer ${TOKEN}`);
  });

  test('pair sırasında iptal geç yanıtın eşleştirme oluşturmasını önler', async () => {
    const { transport, secrets, machine } = setup();
    const pending = deferred<NativeResponse>();
    transport.request.mockReset().mockReturnValue(pending.promise);
    const running = machine.run(offerText(), 'Telefon', 'ios');
    machine.cancel();
    await expect(running).resolves.toEqual({ status: 'idle' });
    pending.resolve(reply({ ...device(), token: TOKEN }));
    await jest.advanceTimersByTimeAsync(0);
    expect(machine.snapshot).toEqual({ status: 'idle' });
    expect(secrets.save).not.toHaveBeenCalled();
    expect(machine.client).toBeNull();
  });

  test('süresi dolmuş veya bozuk QR ağ isteği oluşturmaz', async () => {
    const { transport, machine } = setup();
    await expect(machine.run(offerText(offer({ exp: Math.floor(Date.now() / 1000) })), 'Telefon', 'ios')).resolves.toEqual({ status: 'expired' });
    await expect(machine.run('bozuk', 'Telefon', 'ios')).resolves.toMatchObject({ status: 'error', error: { key: 'offer.invalid' } });
    expect(transport.request).not.toHaveBeenCalled();
  });

  test('ağ kesilmesinden sonra yoklamaya devam eder', async () => {
    const { transport, machine } = setup();
    transport.request.mockRejectedValueOnce({ code: 'NETWORK' }).mockRejectedValueOnce({ code: 'TIMEOUT' })
      .mockResolvedValueOnce(reply(device('active')));
    const running = machine.run(offerText(), 'Telefon', 'android');
    await jest.advanceTimersByTimeAsync(2000);
    expect(machine.snapshot.status).toBe('waiting');
    await jest.advanceTimersByTimeAsync(2000);
    await expect(running).resolves.toMatchObject({ status: 'paired' });
  });

  test('iptal yoklamayı durdurur; yeniden başlatılabilir ve abonelik kaldırılabilir', async () => {
    const { transport, machine } = setup();
    const listener = jest.fn();
    const unsubscribe = machine.subscribe(listener);
    const running = machine.run(offerText(), 'Telefon', 'ios');
    await jest.advanceTimersByTimeAsync(0);
    machine.cancel();
    await expect(running).resolves.toEqual({ status: 'idle' });
    unsubscribe();
    const calls = listener.mock.calls.length;
    transport.request.mockResolvedValueOnce(reply({ ...device(), token: TOKEN })).mockResolvedValueOnce(reply(device('active')));
    const next = machine.run(offerText(), 'Telefon', 'ios');
    await jest.advanceTimersByTimeAsync(2000);
    await expect(next).resolves.toMatchObject({ status: 'paired' });
    expect(listener).toHaveBeenCalledTimes(calls);
  });

  test('saklanan eşleştirmeyi ağ isteği olmadan geri yükler', async () => {
    const { transport, secrets, machine } = setup();
    const qr = offer();
    const info = { id: qr.id, addrs: qr.addrs, port: qr.port, spki: qr.spki, device_id: DEVICE_ID, token: TOKEN };
    await secrets.save(info);
    expect(await machine.restore()).toBe(machine.client);
    const { token: _token, ...summary } = info;
    expect(machine.snapshot).toEqual({ status: 'paired', info: summary });
    const listener = jest.fn();
    machine.subscribe(listener);
    expect(JSON.stringify(listener.mock.calls)).not.toContain(TOKEN);
    expect(transport.request).not.toHaveBeenCalled();
  });

  test('boş gizli depodan eşleştirme oluşturmaz', async () => {
    const { machine } = setup();
    await expect(machine.restore()).resolves.toBeNull();
    expect(machine.snapshot).toEqual({ status: 'idle' });
  });
});
