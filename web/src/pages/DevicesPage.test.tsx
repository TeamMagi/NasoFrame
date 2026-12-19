import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { ApiError, createMockApi } from '../api';
import { ApiProvider } from '../api/ApiContext';
import { i18n, initI18n } from '../i18n';
import { DevicesPage } from './DevicesPage';

vi.mock('qrcode', () => ({ default: { toDataURL: vi.fn(async () => 'data:image/png;base64,example') } }));
beforeEach(async () => { await initI18n(); await i18n.changeLanguage('tr'); });
afterEach(() => { cleanup(); vi.useRealTimers(); });

it('QR metnini göstermez, cihazı onaylar ve yetkiyi onayla kaldırır', async () => {
  vi.useFakeTimers();
  const client = createMockApi({ loadGlb: async () => new ArrayBuffer(0) });
  const list = vi.spyOn(client, 'listDevices');
  const page = render(<ApiProvider client={client}><DevicesPage /></ApiProvider>);
  await act(async () => {});
  fireEvent.click(screen.getByRole('button', { name: 'Telefon ekle' }));
  await act(async () => {});
  expect(screen.getByRole('img')).toHaveAttribute('src', 'data:image/png;base64,example');
  expect(document.body.textContent).not.toContain('nasoframe://pair');
  expect(screen.getByText('Kalan süre: 120 saniye')).toBeInTheDocument();
  await act(async () => { await vi.advanceTimersByTimeAsync(4000); });
  expect(screen.getByText('Kalan süre: 116 saniye')).toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: 'Onayla' }));
  const dialog = screen.getByRole('dialog');
  expect(dialog).toHaveTextContent('Klinik telefonu (örnek) (android)');
  fireEvent.click(within(dialog).getByRole('button', { name: 'Onayla' }));
  await act(async () => {});
  fireEvent.click(screen.getByRole('button', { name: 'Yetkiyi kaldır' }));
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Yetkiyi kaldır' }));
  await act(async () => {});
  expect(screen.getByText('Henüz cihaz yok.')).toBeInTheDocument();
  await act(async () => { await vi.advanceTimersByTimeAsync(116000); });
  expect(screen.getByRole('button', { name: 'Yeni kod' })).toBeInTheDocument();
  page.unmount(); const calls = list.mock.calls.length;
  await act(async () => { await vi.advanceTimersByTimeAsync(4000); });
  expect(list).toHaveBeenCalledTimes(calls);
  client.reset();
});

it('telefon yolu yoksa bilgi verir', async () => {
  const client = createMockApi({ loadGlb: async () => new ArrayBuffer(0) });
  vi.spyOn(client, 'listDevices').mockRejectedValue(new ApiError('http', 'missing', 404, { code: 'not_found', message: 'missing', stage: null, file_id: null, view: null, retryable: false }));
  render(<ApiProvider client={client}><DevicesPage /></ApiProvider>);
  expect(await screen.findByText(/Telefon bağlantısı bu sunucuda kullanılamıyor/)).toBeInTheDocument();
  client.reset();
});
