import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import rig from '../../fixtures/synthetic-head/head.rig.json';
import { isRig } from '../contracts/rig';
import { i18n, initI18n } from '../i18n';
import { ToolPanel } from './ToolPanel';

beforeEach(async () => { vi.clearAllMocks(); await initI18n(); await i18n.changeLanguage('tr'); });
afterEach(cleanup);
const callbacks = { onChange: vi.fn(), onToolFocus: vi.fn(), onCameraFollowChange: vi.fn(), onUndo: vi.fn(), onRedo: vi.fn() };
function show() {
  if (!isRig(rig)) throw new Error('Geçersiz fikstür');
  return render(<ToolPanel state={{ status: 'ready', tools: rig.tools }} values={{}} cameraFollow canUndo={false} canRedo={false} {...callbacks} />);
}
it('rig sınırlarını ve birim adımlarını kullanır, sürükleme ve odağı bildirir', () => {
  show();
  const slider = screen.getByRole('slider', { name: 'Sırt kemeri' });
  expect(slider).toHaveAttribute('min', '-4'); expect(slider).toHaveAttribute('max', '2'); expect(slider).toHaveAttribute('step', '0.1');
  expect(screen.getByRole('slider', { name: 'Uç rotasyonu' })).toHaveAttribute('step', '0.5');
  fireEvent.focus(slider); expect(callbacks.onToolFocus).toHaveBeenCalledWith('dorsal_hump');
  fireEvent.pointerDown(slider); fireEvent.change(slider, { target: { value: '1' } });
  expect(callbacks.onChange).toHaveBeenLastCalledWith({ dorsal_hump: 1 }, { commit: false });
  fireEvent.pointerUp(slider); expect(callbacks.onChange).toHaveBeenLastCalledWith({ dorsal_hump: 1 }, { commit: true });
});
it('sayıyı sınırlar ve sıfırlama düğmelerini yönetir', () => {
  const { rerender } = show();
  const number = screen.getByRole('spinbutton', { name: 'Sırt kemeri değeri' });
  fireEvent.change(number, { target: { value: '99' } }); fireEvent.blur(number);
  expect(callbacks.onChange).toHaveBeenLastCalledWith({ dorsal_hump: 2 }, { commit: true });
  callbacks.onChange.mockClear();
  fireEvent.change(number, { target: { value: '' } }); fireEvent.blur(number);
  expect(callbacks.onChange).not.toHaveBeenCalled(); expect(number).toHaveValue(0);
  expect(screen.getByRole('button', { name: 'Sırt kemeri sıfırla' })).toBeDisabled();
  if (!isRig(rig)) throw new Error('Geçersiz fikstür');
  rerender(<ToolPanel state={{ status: 'ready', tools: rig.tools }} values={{ dorsal_hump: 1 }} cameraFollow canUndo canRedo {...callbacks} />);
  fireEvent.click(screen.getByRole('button', { name: 'Sırt kemeri sıfırla' }));
  expect(callbacks.onChange).toHaveBeenLastCalledWith({ dorsal_hump: 0 }, { commit: true });
  fireEvent.click(screen.getByRole('button', { name: 'Tümünü sıfırla' }));
  expect(callbacks.onChange).toHaveBeenLastCalledWith({}, { commit: true });
});
it.each([
  ['no_rig', 'Bu model için rig dosyası henüz alınamıyor; burun araçları kapalı.'],
  ['no_model', 'Burun araçları için bir model seçin.'],
  ['loading', 'Burun araçları yükleniyor…'],
  ['unsupported_model', 'Bu model burun araçlarını desteklemiyor.'],
  ['error', 'Burun araçları başlatılamadı.'],
] as const)('kullanılamama nedenini gösterir: %s', (reason, message) => {
  render(<ToolPanel state={{ status: 'unavailable', reason }} values={{}} cameraFollow={false} canUndo={false} canRedo={false} {...callbacks} />);
  expect(screen.getByText(message)).toBeInTheDocument();
  expect(screen.queryByRole('slider')).not.toBeInTheDocument();
});
