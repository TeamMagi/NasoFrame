import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import { createMemoryRouter, RouterProvider } from 'react-router';
import { routes } from './router';
import { i18n, initI18n } from '../i18n';

beforeEach(async () => {
  await initI18n();
  await i18n.changeLanguage('tr');
  // jsdom gerçek WebGL bağlamı sağlamaz; hata yolu deterministik çalışır.
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
  vi.spyOn(console, 'error').mockImplementation(() => undefined);
  vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>(() => {})));
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

describe('Uygulama yönlendirmesi', () => {
  it.each([
    ['/yukleme', 'Yükleme'],
    ['/isler', 'İşler / İlerleme'],
    ['/goruntuleyici', 'Görüntüleyici'],
    ['/goruntuleyici/test-is', 'Görüntüleyici'],
    ['/hastalar', 'Hastalar'],
    ['/bilinmeyen', '404 — Sayfa bulunamadı'],
  ])('%s doğru sayfayı gösterir', async (path, title) => {
    const router = createMemoryRouter(routes, { initialEntries: [path] });
    try {
      render(<RouterProvider router={router} />);
      expect(await screen.findByRole('heading', { level: 1, name: title })).toBeInTheDocument();
      if (path === '/goruntuleyici') {
        expect(await screen.findByRole('alert')).toHaveTextContent(i18n.t('viewer.webglError'));
      }
      if (path.startsWith('/goruntuleyici')) expect(screen.getByRole('link', { name: 'Görüntüleyici' })).toHaveAttribute('aria-current', 'page');
    } finally { router.dispose(); }
  });

  it('kök adresi yüklemeye yönlendirir', async () => {
    const router = createMemoryRouter(routes, { initialEntries: ['/'] });
    try {
      render(<RouterProvider router={router} />);
      expect(await screen.findByRole('heading', { level: 1, name: 'Yükleme' })).toBeInTheDocument();
      await waitFor(() => expect(router.state.location.pathname).toBe('/yukleme'));
      expect(screen.getByRole('link', { name: 'Yükleme' })).toHaveAttribute('aria-current', 'page');
    } finally { router.dispose(); }
  });
});
