// @vitest-environment node
import { afterEach, describe, expect, it, vi } from 'vitest';
import { readApiConfig } from './config';

afterEach(() => vi.restoreAllMocks());

describe('API yapılandırması', () => {
  it('varsayılan olarak backend gerektirmeyen mock modunu seçer', () => {
    expect(readApiConfig({})).toEqual({ mode: 'mock', baseUrl: 'http://127.0.0.1:48080' });
  });

  it('real modunu ve özel URL değerini okur', () => {
    expect(readApiConfig({ VITE_API_MODE: 'real', VITE_API_URL: 'http://localhost:48081' }))
      .toEqual({ mode: 'real', baseUrl: 'http://localhost:48081' });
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
    try {
      expect(readApiConfig()).toEqual({ mode: 'real', baseUrl: 'http://localhost:1234' });
    } finally {
      vi.unstubAllEnvs();
    }
  });
});
