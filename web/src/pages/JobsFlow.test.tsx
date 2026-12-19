import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { createMemoryRouter, RouterProvider } from 'react-router';
import { ApiError, createMockApi } from '../api';
import { ApiProvider } from '../api/ApiContext';
import type { ApiClient, SubscribeOptions } from '../api';
import type { JobRequest, JobStatusResponse, ProgressEvent } from '../contracts';
import { i18n, initI18n } from '../i18n';
import { rememberJob } from '../jobs/store';
import { JobsPage } from './JobsPage';
import { UploadPage } from './UploadPage';

const request: JobRequest = { schema_version: 1, quality: 'fast', media: [{ file_id: 'photo', kind: 'photo', view: 'front' }] };
const status: JobStatusResponse = { schema_version: 1, job_id: 'job-test', state: 'running', stage: 'fit', stage_progress: 0.25, error: null, result: null };
const event = (overrides: Partial<ProgressEvent>): ProgressEvent => ({ schema_version: 1, job_id: 'job-test', state: 'running', stage: 'fit', stage_progress: 0.25, error: null, message: null, at_unix_ms: 0, ...overrides });
function setup(client: ApiClient, path: string) {
  const router = createMemoryRouter([{ path: '/yukleme', element: <UploadPage /> }, { path: '/isler/:jobId?', element: <JobsPage /> }], { initialEntries: [path] });
  const view = render(<ApiProvider client={client}><RouterProvider router={router} /></ApiProvider>);
  return { ...view, router };
}
function api() { return createMockApi({ loadGlb: async () => new ArrayBuffer(0), randomId: () => 'job-test' }); }
beforeEach(async () => { await initI18n(); await i18n.changeLanguage('tr'); });
afterEach(() => { cleanup(); vi.useRealTimers(); });

describe('Yükleme ve iş ekranları', () => {
  it('başlatma hatasında seçim ve uçuşta istek korumasını uygular', async () => {
    const client = api();
    const create = vi.spyOn(client, 'createJob').mockRejectedValueOnce(new ApiError('network')).mockImplementation(() => new Promise(() => {}));
    const { router } = setup(client, '/yukleme');
    const check = (await screen.findAllByRole('checkbox'))[0]!;
    fireEvent.click(check);
    fireEvent.click(screen.getByRole('button', { name: 'İşi başlat' }));
    const retry = await screen.findByRole('button', { name: 'Yeniden dene' });
    fireEvent.click(check);
    expect(retry).toBeDisabled();
    fireEvent.click(check);
    act(() => { fireEvent.click(retry); fireEvent.click(retry); });
    expect(create).toHaveBeenCalledTimes(2);
    expect(screen.getByRole('button', { name: 'İşi başlat' })).toBeDisabled();
    client.reset(); router.dispose();
  });
  it('abonelik olaysız biterse durumu yeniden alır', async () => {
    const client = api();
    const get = vi.spyOn(client, 'getJob').mockResolvedValueOnce(status).mockResolvedValueOnce({ ...status, state: 'succeeded' });
    vi.spyOn(client, 'subscribe').mockResolvedValue();
    vi.spyOn(client, 'getValidation').mockResolvedValue(null);
    const { router } = setup(client, '/isler/job-test');
    expect(await screen.findByRole('link', { name: 'Modeli aç' })).toBeInTheDocument();
    expect(get).toHaveBeenCalledTimes(2);
    client.reset(); router.dispose();
  });
  it.each(['yanıt', '409 sonrası yenileme'])('iş değişince eski iptal %s sonucunu yok sayar', async (mode) => {
    const client = api();
    let finish: ((value: JobStatusResponse) => void) | undefined;
    const deferred = new Promise<JobStatusResponse>((resolve) => { finish = resolve; });
    const get = vi.spyOn(client, 'getJob').mockImplementation((id) => {
      if (id === 'A' && mode === '409 sonrası yenileme' && get.mock.calls.filter(([key]) => key === 'A').length > 1) return deferred;
      return Promise.resolve({ ...status, job_id: id });
    });
    vi.spyOn(client, 'subscribe').mockImplementation(() => new Promise<void>(() => {}));
    const cancel = vi.spyOn(client, 'cancelJob').mockImplementation(() => mode === 'yanıt' ? deferred : Promise.reject(new ApiError('http', 'conflict', 409)));
    const { router } = setup(client, '/isler/A');
    const button = await screen.findByRole('button', { name: 'İptal et' });
    act(() => { fireEvent.click(button); fireEvent.click(button); });
    expect(cancel).toHaveBeenCalledTimes(1);
    if (mode !== 'yanıt') await waitFor(() => expect(get).toHaveBeenCalledTimes(2));
    await act(async () => { await router.navigate('/isler/B'); });
    await screen.findByText('İş ayrıntısı: B');
    await act(async () => { finish?.({ ...status, job_id: 'A', state: 'cancelled' }); await deferred; });
    expect(screen.getByRole('button', { name: 'İptal et' })).toBeInTheDocument();
    expect(screen.queryByText('İptal edildi')).not.toBeInTheDocument();
    client.reset(); router.dispose();
  });
  it('kalıcı canlı bölgede durumu duyurur ve ilerlemeyi aşamayla adlandırır', async () => {
    const client = api(); let emit: ((value: ProgressEvent) => void) | undefined;
    vi.spyOn(client, 'getJob').mockResolvedValue({ ...status, stage_progress: null });
    vi.spyOn(client, 'subscribe').mockImplementation((_id, callback) => { emit = callback; return new Promise<void>(() => {}); });
    const { router, container } = setup(client, '/isler/job-test');
    const live = container.querySelector('[aria-live="polite"]');
    expect(live).not.toBeNull();
    expect(live).toHaveAttribute('aria-live', 'polite');
    const bar = await screen.findByRole('progressbar', { name: /Modeli uyarlama/i });
    expect(bar).not.toHaveAttribute('aria-valuenow');
    act(() => emit?.(event({ stage_progress: 1.5, message: 'İlerliyor' })));
    expect(live).toHaveTextContent('İlerliyor');
    expect(bar).toHaveAttribute('aria-valuenow', '100');
    expect(screen.getByText(/Modeli uyarlama — 100%/)).toHaveAttribute('aria-current', 'step');
    client.reset(); router.dispose();
  });
  it('yükleme, görünüm ve kalite seçimini iş isteğine aktarır', async () => {
    const client = api(); const create = vi.spyOn(client, 'createJob');
    const { router } = setup(client, '/yukleme');
    const checks = await screen.findAllByRole('checkbox');
    expect(screen.getByRole('button', { name: 'İşi başlat' })).toBeDisabled();
    fireEvent.click(checks[0]!);
    fireEvent.change(screen.getAllByLabelText('Görünüm')[0]!, { target: { value: 'right_profile' } });
    fireEvent.change(screen.getByLabelText('Kalite'), { target: { value: 'fast' } });
    fireEvent.click(screen.getByRole('button', { name: 'İşi başlat' }));
    await waitFor(() => expect(router.state.location.pathname).toBe('/isler/job-test'));
    expect(create).toHaveBeenCalledWith({ schema_version: 1, quality: 'fast', media: [{ file_id: 'fake:upload:front', kind: 'photo', view: 'right_profile' }] });
    client.reset(); router.dispose();
  });
  it('boş listeyi ve yeniden denenebilir hatayı gösterir', async () => {
    const client = api(); vi.spyOn(client, 'listUploads').mockRejectedValueOnce(new ApiError('network')).mockResolvedValue([]);
    const { router } = setup(client, '/yukleme');
    expect(await screen.findByRole('alert')).toHaveTextContent('Bağlantı kurulamadı');
    fireEvent.click(screen.getByRole('button', { name: 'Yeniden dene' }));
    expect(await screen.findByText('Henüz telefondan gelen fotoğraf yok')).toBeInTheDocument();
    client.reset(); router.dispose();
  });
  it('olayla ilerler, iptal bekler ve çıkışta aboneliği kapatır', async () => {
    const client = api(); let emit: ((value: ProgressEvent) => void) | undefined; let signal: AbortSignal | undefined;
    vi.spyOn(client, 'getJob').mockResolvedValue(status);
    vi.spyOn(client, 'subscribe').mockImplementation((_id: string, callback: (value: ProgressEvent) => void, options?: SubscribeOptions) => { emit = callback; signal = options?.signal; return new Promise<void>(() => {}); });
    vi.spyOn(client, 'cancelJob').mockResolvedValue(status);
    const { unmount, router } = setup(client, '/isler/job-test');
    await screen.findByRole('button', { name: 'İptal et' });
    act(() => emit?.(event({ stage: 'refine', stage_progress: 0.6, message: 'İlerliyor' })));
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '60');
    expect(screen.getByText('Modeli iyileştirme — 60%')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'İptal et' }));
    expect(await screen.findByRole('button', { name: 'İptal ediliyor…' })).toBeDisabled();
    act(() => emit?.(event({ state: 'cancelled' })));
    expect(screen.getByText('İptal edildi')).toBeInTheDocument();
    unmount(); expect(signal?.aborted).toBe(true); client.reset(); router.dispose();
  });
  it('başarı raporunu ve başarısızlıkta aynı medya ile yeni iş seçeneğini gösterir', async () => {
    const client = api(); let emit: ((value: ProgressEvent) => void) | undefined;
    vi.spyOn(client, 'getJob').mockResolvedValue(status);
    vi.spyOn(client, 'subscribe').mockImplementation((_id, callback) => { emit = callback; return new Promise<void>(() => {}); });
    vi.spyOn(client, 'getValidation').mockResolvedValue({ schema_version: 1, photos: [], issues: [{ code: 'blurry', severity: 'blocking', message: '', view: null, file_id: null }, { code: 'glasses', severity: 'warning', message: '', view: null, file_id: null }] });
    rememberJob('job-test', request);
    const { router } = setup(client, '/isler/job-test');
    await screen.findByRole('button', { name: 'İptal et' });
    act(() => emit?.(event({ state: 'succeeded' })));
    expect(await screen.findByText('Bulanık görüntü')).toBeInTheDocument();
    expect(screen.getByText('Uyarılar')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Modeli aç' })).toHaveAttribute('href', '/goruntuleyici/job-test');
    act(() => emit?.(event({ state: 'failed', error: { code: 'timeout', message: '', stage: null, file_id: null, view: null, retryable: true } })));
    expect(screen.getByText('İşlem zaman aşımına uğradı.')).toBeInTheDocument();
    const create = vi.spyOn(client, 'createJob');
    fireEvent.click(screen.getByRole('button', { name: 'Yeniden dene' }));
    await waitFor(() => expect(create).toHaveBeenCalledWith(request));
    client.reset(); router.dispose();
  });
  it('sahte API ile yüklemeden başarıya ilerler', async () => {
    const client = api(); const { router } = setup(client, '/yukleme');
    fireEvent.click((await screen.findAllByRole('checkbox'))[0]!);
    vi.useFakeTimers();
    fireEvent.click(screen.getByRole('button', { name: 'İşi başlat' }));
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    await act(async () => { await vi.runAllTimersAsync(); });
    // Rapor, iş tamamlandıktan sonra ayrı bir effect ile istenir.
    vi.useRealTimers();
    expect(screen.getByRole('link', { name: 'Modeli aç' })).toBeInTheDocument();
    expect(await screen.findByText(/Saç yüzü kapatıyor\s*—\s*Ön/)).toBeInTheDocument();
    client.reset(); router.dispose();
  });
});
