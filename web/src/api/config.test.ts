// @vitest-environment node
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createApi } from './index';
import { readApiConfig } from './config';

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('API yapılandırması', () => {
  it('masaüstü kabuğunun adresini ve belirtecini ortamdan öncelikli okur', () => {
    vi.stubGlobal('window', {
      __NASOFRAME_API__: { baseUrl: 'http://127.0.0.1:54321/', token: 'sentetik-masaustu-belirteci' },
    });
    expect(readApiConfig({ VITE_API_MODE: 'mock', VITE_API_URL: 'http://localhost:48080', VITE_API_TOKEN: 'sentetik-ortam' }))
      .toEqual({ mode: 'real', baseUrl: 'http://127.0.0.1:54321', token: 'sentetik-masaustu-belirteci' });
  });

  it('masaüstü bilgisi olmayan tarayıcıda mevcut ortam davranışını korur', () => {
    vi.stubGlobal('window', {});
    expect(readApiConfig({ VITE_API_MODE: 'real', VITE_API_TOKEN: 'sentetik-ortam' }))
      .toEqual({ mode: 'real', baseUrl: 'http://127.0.0.1:48080', token: 'sentetik-ortam' });
  });

  it('window bulunmayan ortamda varsayılan davranışı korur', () => {
    vi.stubGlobal('window', undefined);
    expect(readApiConfig({})).toEqual({ mode: 'mock', baseUrl: 'http://127.0.0.1:48080', token: null });
  });

  it('varsayılan olarak backend gerektirmeyen mock modunu seçer', () => {
    expect(readApiConfig({})).toEqual({ mode: 'mock', baseUrl: 'http://127.0.0.1:48080', token: null });
  });

  it('real modunu ve özel URL değerini okur', () => {
    expect(readApiConfig({ VITE_API_MODE: 'real', VITE_API_URL: 'http://localhost:48081' }))
      .toEqual({ mode: 'real', baseUrl: 'http://localhost:48081', token: null });
  });

  it('belirteci okur, boş değeri yok sayar', () => {
    expect(readApiConfig({ VITE_API_TOKEN: 'sentetik-belirtec' }).token).toBe('sentetik-belirtec');
    expect(readApiConfig({ VITE_API_TOKEN: '' }).token).toBeNull();
  });

  it('createApi belirteci Authorization başlığıyla gönderir', async () => {
    const fetcher = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response(null, { status: 401 }));
    const api = createApi({ mode: 'real', baseUrl: 'http://127.0.0.1:48080', token: 'sentetik-belirtec' });
    await expect(api.health()).rejects.toMatchObject({ kind: 'http', status: 401, retryable: false });
    expect(new Headers(fetcher.mock.calls[0]?.[1]?.headers).get('Authorization')).toBe('Bearer sentetik-belirtec');
  });

  it('URL sonundaki tüm eğik çizgileri kaldırır', () => {
    expect(readApiConfig({ VITE_API_MODE: 'mock', VITE_API_URL: 'http://localhost:48080///' }).baseUrl)
      .toBe('http://localhost:48080');
  });

  it.each(['başka', 'REAL', ''])('geçersiz modu mock yapar ve uyarır: %j', (mode) => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    expect(readApiConfig({ VITE_API_MODE: mode }).mode).toBe('mock');
    expect(warn).toHaveBeenCalledOnce();
  });

  it('parametre verilmediğinde Vite ortamını okur', () => {
    vi.stubEnv('VITE_API_MODE', 'real');
    vi.stubEnv('VITE_API_URL', 'http://localhost:1234/');
    vi.stubEnv('VITE_API_TOKEN', '');
    try {
      expect(readApiConfig()).toEqual({ mode: 'real', baseUrl: 'http://localhost:1234', token: null });
    } finally {
      vi.unstubAllEnvs();
    }
  });
});
