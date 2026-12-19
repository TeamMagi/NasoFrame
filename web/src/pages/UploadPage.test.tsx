import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import { ApiError, createMockApi } from '../api';
import { ApiProvider } from '../api/ApiContext';
import { i18n, initI18n } from '../i18n';
import { UploadPage } from './UploadPage';

beforeEach(async () => { await initI18n(); await i18n.changeLanguage('tr'); });
afterEach(() => { cleanup(); vi.useRealTimers(); vi.restoreAllMocks(); });

it('çekimleri gruplar ve seçimleri koruyarak yalnız görünürken yeniler', async () => {
  vi.useFakeTimers();
  const client = createMockApi({ loadGlb: async () => new ArrayBuffer(0) });
  const list = vi.spyOn(client, 'listUploads');
  const page = render(<ApiProvider client={client}><MemoryRouter><UploadPage /></MemoryRouter></ApiProvider>);
  await act(async () => {});
  expect(screen.getAllByRole('heading', { name: /Çekim seti/ })).toHaveLength(1);
  const checkbox = screen.getAllByRole('checkbox')[0];
  if (!checkbox) throw new Error('Seçim eksik');
  fireEvent.click(checkbox);
  await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
  expect(checkbox).toBeChecked();
  expect(list).toHaveBeenCalledTimes(2);
  const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
  await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
  expect(list).toHaveBeenCalledTimes(2);
  hidden.mockRestore(); page.unmount();
  await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
  expect(list).toHaveBeenCalledTimes(2);
  client.reset();
});

it('telefon yolu bulunmadığında bilgi gösterir ve yenilemeyle tekrar yükler', async () => {
  const client = createMockApi({ loadGlb: async () => new ArrayBuffer(0) });
  const list = vi.spyOn(client, 'listUploads').mockRejectedValueOnce(new ApiError('http', 'Yol bulunamadı.', 404, {
    code: 'not_found', message: 'Yol bulunamadı.', stage: null, file_id: null, view: null, retryable: false,
  })).mockResolvedValueOnce([]);
  render(<ApiProvider client={client}><MemoryRouter><UploadPage /></MemoryRouter></ApiProvider>);
  expect(await screen.findByText('Telefon bağlantısı bu sunucuda kullanılamıyor. Telefondan gelen fotoğraflar masaüstü uygulamasında listelenir.')).toHaveAttribute('role', 'status');
  expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  expect(screen.queryByRole('button', { name: 'Yeniden dene' })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: 'Yenile' }));
  expect(await screen.findByText('Henüz telefondan gelen fotoğraf yok')).toBeInTheDocument();
  expect(list).toHaveBeenCalledTimes(2);
  client.reset();
});

it('farklı bir 404 hatasını genel hata olarak gösterir', async () => {
  const client = createMockApi({ loadGlb: async () => new ArrayBuffer(0) });
  vi.spyOn(client, 'listUploads').mockRejectedValueOnce(new ApiError('http', 'missing', 404));
  render(<ApiProvider client={client}><MemoryRouter><UploadPage /></MemoryRouter></ApiProvider>);
  expect(await screen.findByRole('alert')).toHaveTextContent('Beklenmeyen bir hata oluştu.');
  expect(screen.getByRole('button', { name: 'Yeniden dene' })).toBeInTheDocument();
  client.reset();
});
