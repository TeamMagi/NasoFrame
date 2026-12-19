import { describe, expect, it } from 'vitest';
import { commit, createHistory, redo, undo, toEdits } from './history';
import rig from '../../fixtures/synthetic-head/head.rig.json';
import { isRig } from '../contracts/rig';

describe('araç geçmişi', () => {
  it('kaydetme, geri alma ve yineleme yapar; yeni kayıt yinelemeyi temizler', () => {
    const first = createHistory({});
    const second = commit(first, { dorsal_hump: 1 });
    expect(second.canUndo).toBe(true);
    const back = undo(second);
    expect(back.present).toEqual({});
    expect(redo(back).present).toEqual({ dorsal_hump: 1 });
    expect(commit(back, { dorsal_hump: 2 }).canRedo).toBe(false);
    expect(commit(first, { dorsal_hump: 0 })).toBe(first);
  });
  it('yalnız son 100 adımı saklar', () => {
    let history = createHistory({ x: 0 });
    for (let i = 1; i <= 105; i++) history = commit(history, { x: i });
    for (let i = 0; i < 100; i++) history = undo(history);
    expect(history.present).toEqual({ x: 5 });
    expect(history.canUndo).toBe(false);
  });
  it('sıfır olmayan düzenlemeleri rig sırasıyla üretir', () => {
    if (!isRig(rig)) throw new Error('Geçersiz fikstür');
    expect(toEdits(rig.tools, { tip_rotation: 2, dorsal_hump: -1, alar_width: 0 })).toEqual([{ tool: 'dorsal_hump', value: -1 }, { tool: 'tip_rotation', value: 2 }]);
  });
});
