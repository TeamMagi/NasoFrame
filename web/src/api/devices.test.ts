// @vitest-environment node
import { afterEach, expect, it, vi } from 'vitest';
import { createHttpApi } from './http';
import { createMockApi } from './mock';

afterEach(() => { vi.useRealTimers(); });

it('cihaz HTTP uçlarını, gövdeleri ve başarı kodlarını denetler', async () => {
  const device = { id: 'a'.repeat(32), name: 'Telefon', platform: 'android', kind: 'phone', state: 'pending', created_at: 1, last_seen_at: 2, address: null };
  const fetcher = vi.fn<typeof fetch>().mockResolvedValueOnce(Response.json({ uri: 'nasoframe://pair?d=abc', svg: '<svg/>', expires_at: 123 }))
    .mockResolvedValueOnce(Response.json([device])).mockResolvedValueOnce(new Response(null, { status: 204 }))
    .mockResolvedValueOnce(new Response(null, { status: 204 })).mockResolvedValueOnce(Response.json([{ ...device, state: 'unknown' }]));
  const api = createHttpApi({ baseUrl: 'http://localhost', fetch: fetcher });
  await api.startPairing('phone');
  expect(fetcher.mock.calls[0]?.[1]?.body).toBe('{"kind":"phone"}');
  expect(await api.listDevices()).toEqual([device]);
  await api.approveDevice('a/b'); await api.revokeDevice('a/b');
  expect(fetcher.mock.calls[2]?.[0]).toBe('http://localhost/v1/link/devices/a%2Fb/approve');
  expect(fetcher.mock.calls[3]?.[1]?.method).toBe('DELETE');
  await expect(api.listDevices()).rejects.toMatchObject({ kind: 'protocol' });
});

it('sahte cihaz üç saniyede belirir, onaylanır ve kaldırılır', async () => {
  vi.useFakeTimers();
  const api = createMockApi({ loadGlb: async () => new ArrayBuffer(0) });
  const offer = await api.startPairing();
  expect(offer.expires_at - Math.floor(Date.now() / 1000)).toBe(120);
  expect(await api.listDevices()).toEqual([]);
  await vi.advanceTimersByTimeAsync(3000);
  const [device] = await api.listDevices();
  expect(device?.state).toBe('pending');
  if (!device) throw new Error('Cihaz eksik');
  await api.approveDevice(device.id);
  expect((await api.listDevices())[0]?.state).toBe('active');
  await api.revokeDevice(device.id);
  expect(await api.listDevices()).toEqual([]);
  api.reset();
});
