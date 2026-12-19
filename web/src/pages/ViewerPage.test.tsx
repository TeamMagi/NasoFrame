import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useImperativeHandle } from 'react';
import type { Ref } from 'react';
import { MemoryRouter } from 'react-router';
import { Object3D } from 'three';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initI18n, i18n } from '../i18n';
import type { ViewLabel } from '../contracts';
import type { ViewerHandle } from '../viewer/ViewerCanvas';
import type { ViewerModelState } from '../viewer/useViewerModel';
import { VIEW_ORDER } from '../viewer/views';
import { ViewerPage } from './ViewerPage';
import rig from '../../fixtures/synthetic-head/head.rig.json';
import { isRig } from '../contracts/rig';

const mocks = vi.hoisted(() => {
  function initialState(): ViewerModelState { return { status: 'loading' }; }
  function initialCallback(): ((value: ViewLabel | null) => void) | undefined { return undefined; }
  return { setView: vi.fn(), resetView: vi.fn(), invalidate: vi.fn(), setEdits: vi.fn(), load: vi.fn(), state: initialState(), onViewChange: initialCallback(), mode: 'mock' };
});
vi.mock('../nose/useNoseEditor', () => ({ useNoseEditor: () => ({ state: mocks.state.status === 'ready' && isRig(rig) ? { status: 'ready', tools: rig.tools } : { status: 'unavailable', reason: 'loading' }, setEdits: mocks.setEdits, lastError: null }) }));
vi.mock('../api', async (original) => ({ ...await original<typeof import('../api')>(), readApiConfig: () => ({ mode: mocks.mode, baseUrl: '' }) }));
vi.mock('../viewer/useViewerModel', () => ({ useViewerModel: (source: unknown, attempt: number) => { mocks.load(source, attempt); return mocks.state; } }));
vi.mock('../viewer/ViewerCanvas', () => ({ ViewerCanvas: ({ ref, onViewChange }: { ref?: Ref<ViewerHandle>; onViewChange?: (value: ViewLabel | null) => void }) => {
  useImperativeHandle(ref, () => ({ setView: mocks.setView, resetView: mocks.resetView, invalidate: mocks.invalidate }));
  mocks.onViewChange = onViewChange;
  return <div />;
} }));

const ready: ViewerModelState = { status: 'ready', model: { root: new Object3D(), meshes: [], vertexCount: 1, bounds: { center: [0, 0, 0], radius: 1 }, dispose: vi.fn() }, rig, glbToRig: new Uint32Array([0]), rigVertexCount: 1 };
beforeEach(async () => { await initI18n(); await i18n.changeLanguage('tr'); mocks.state = ready; mocks.mode = 'mock'; });
afterEach(() => { cleanup(); vi.clearAllMocks(); });
function show() { return render(<MemoryRouter><ViewerPage /></MemoryRouter>); }

describe('görüntüleyici sayfası', () => {
  it('önizleme sırasında geçmişi kilitler ve tamamlanan değişikliği mevcut geçmişe ekler', () => {
    show();
    const slider = screen.getByRole('slider', { name: 'Sırt kemeri' });
    const undoButton = screen.getByRole('button', { name: 'Geri al' });
    const redoButton = screen.getByRole('button', { name: 'Yinele' });
    fireEvent.change(slider, { target: { value: '1' } });
    fireEvent.change(slider, { target: { value: '2' } });
    fireEvent.keyDown(slider, { key: 'z', ctrlKey: true });
    expect(undoButton).toBeEnabled();
    expect(redoButton).toBeEnabled();

    fireEvent.pointerDown(slider);
    fireEvent.change(slider, { target: { value: '-3' } });
    expect(mocks.setEdits).toHaveBeenLastCalledWith([{ tool: 'dorsal_hump', value: -3 }]);
    expect(undoButton).toBeDisabled();
    expect(redoButton).toBeDisabled();
    fireEvent.keyDown(slider, { key: 'z', ctrlKey: true });
    fireEvent.keyDown(slider, { key: 'z', ctrlKey: true, shiftKey: true });
    fireEvent.keyDown(slider, { key: 'y', ctrlKey: true });
    fireEvent.click(undoButton);
    fireEvent.click(redoButton);
    expect(mocks.setEdits).toHaveBeenLastCalledWith([{ tool: 'dorsal_hump', value: -3 }]);

    fireEvent.pointerUp(slider);
    expect(undoButton).toBeEnabled();
    expect(redoButton).toBeDisabled();
    fireEvent.keyDown(slider, { key: 'z', ctrlKey: true });
    expect(mocks.setEdits).toHaveBeenLastCalledWith([{ tool: 'dorsal_hump', value: 1 }]);
    fireEvent.keyDown(slider, { key: 'z', ctrlKey: true, shiftKey: true });
    expect(mocks.setEdits).toHaveBeenLastCalledWith([{ tool: 'dorsal_hump', value: -3 }]);
  });
  it('düzenleme, geçmiş ve kamera takibini bağlar', () => {
    show();
    const slider = screen.getByRole('slider', { name: 'Sırt kemeri' });
    fireEvent.change(slider, { target: { value: '1' } });
    expect(mocks.setEdits).toHaveBeenLastCalledWith([{ tool: 'dorsal_hump', value: 1 }]);
    fireEvent.keyDown(slider, { key: 'z', ctrlKey: true });
    expect(mocks.setEdits).toHaveBeenLastCalledWith([]);
    fireEvent.keyDown(slider, { key: 'y', ctrlKey: true });
    expect(mocks.setEdits).toHaveBeenLastCalledWith([{ tool: 'dorsal_hump', value: 1 }]);
    fireEvent.keyDown(screen.getByRole('spinbutton', { name: 'Sırt kemeri değeri' }), { key: 'z', ctrlKey: true });
    expect(mocks.setEdits).toHaveBeenLastCalledWith([{ tool: 'dorsal_hump', value: 1 }]);
    fireEvent.focus(slider); expect(mocks.setView).toHaveBeenLastCalledWith('left_profile');
    mocks.setView.mockClear();
    fireEvent.click(screen.getByRole('checkbox', { name: 'Araç seçince kamerayı çevir' }));
    fireEvent.focus(screen.getByRole('slider', { name: 'Kanat genişliği' }));
    expect(mocks.setView).not.toHaveBeenCalled();
  });
  it('düğmeler ve kısayollar sıralı görünümleri ve sıfırlamayı çağırır', () => {
    show();
    expect(screen.getByRole('group', { name: 'Görünümler' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Ön' })).toHaveAttribute('aria-pressed', 'true');
    const names = ['Ön', 'Sol oblik', 'Sağ oblik', 'Sol profil', 'Sağ profil', 'Bazal'];
    names.forEach((name, index) => {
      const button = screen.getByRole('button', { name });
      expect(button).toHaveAttribute('aria-keyshortcuts', String(index + 1));
      expect(button.querySelector('[aria-hidden="true"]')).toHaveTextContent(String(index + 1));
      fireEvent.click(button); fireEvent.keyDown(window, { key: String(index + 1) });
      expect(mocks.setView).toHaveBeenCalledWith(VIEW_ORDER[index]);
    });
    expect(mocks.setView).toHaveBeenCalledTimes(12);
    fireEvent.click(screen.getByRole('button', { name: 'Görünümü sıfırla' })); fireEvent.keyDown(window, { key: '0' });
    expect(mocks.resetView).toHaveBeenCalledTimes(2);
    fireEvent.keyDown(screen.getByLabelText('Yerel GLB aç'), { key: '1' });
    fireEvent.keyDown(window, { key: '1', ctrlKey: true });
    expect(mocks.setView).toHaveBeenCalledTimes(12);
    act(() => mocks.onViewChange?.(null));
    for (const name of names) expect(screen.getByRole('button', { name })).toHaveAttribute('aria-pressed', 'false');
  });
  it('geliştirme dosyasını erişilebilir etiketle seçer', () => {
    show();
    const input = screen.getByLabelText('Yerel GLB aç');
    expect(screen.getByText('Geliştirme')).toBeInTheDocument();
    const file = new File(['model'], 'model.glb', { type: 'model/gltf-binary' });
    fireEvent.change(input, { target: { files: [file] } });
    expect(mocks.load).toHaveBeenLastCalledWith({ kind: 'file', file }, 0);
  });
  it('hatayı ve yeniden deneme düğmesini gösterir', () => {
    mocks.state = { status: 'error', reason: 'not_found' }; show();
    expect(screen.getByRole('alert')).toHaveTextContent('İş veya model bulunamadı.');
    fireEvent.click(screen.getByRole('button', { name: 'Yeniden dene' }));
    expect(mocks.load).toHaveBeenLastCalledWith({ kind: 'sample' }, 1);
    expect(screen.getByRole('button', { name: 'Ön' })).toBeDisabled();
  });
  it('gerçek modda iş seçilmediğinde boş durumu gösterir', () => {
    mocks.mode = 'real'; mocks.state = { status: 'idle' }; show();
    expect(screen.getByText(/Önce tamamlanmış bir iş seçin/)).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'İşler / İlerleme' })).toHaveAttribute('href', '/isler');
  });
});
