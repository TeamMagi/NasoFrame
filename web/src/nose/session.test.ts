// @vitest-environment node
import { beforeEach, describe, expect, it, vi } from 'vitest';
import rig from '../../../docs/contracts/rig/synthetic_tiny42.rig.json';

const fakes = vi.hoisted(() => ({
  init: vi.fn<(options: unknown) => Promise<unknown>>(),
  construct: vi.fn<(...args: unknown[]) => void>(),
  affected: vi.fn<() => Uint32Array>(),
  deform: vi.fn<(edits: string) => Float32Array>(),
  free: vi.fn<() => void>(),
}));

vi.mock('./pkg/naso_nose', () => ({
  default: fakes.init,
  NoseSession: class {
    constructor(...args: unknown[]) { fakes.construct(...args); }
    affected() { return fakes.affected(); }
    deform(edits: string) { return fakes.deform(edits); }
    free() { fakes.free(); }
  },
}));

const options = () => ({
  rig,
  glbPositions: new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0]),
  glbToRig: new Uint32Array([0, 1, 2]),
  rigVertexCount: 3,
});

beforeEach(() => {
  vi.resetModules();
  vi.resetAllMocks();
  fakes.init.mockResolvedValue({});
  fakes.affected.mockReturnValue(new Uint32Array([1, 2]));
  fakes.deform.mockReturnValue(new Float32Array([1, 0, 0, 0, 1, 0]));
});

describe('burun WASM sarmalayıcısı', () => {
  it.each([
    'invalid_rig', 'missing_landmark', 'unknown_tool', 'duplicate_tool',
    'value_out_of_range', 'invalid_geometry', 'invalid_mapping',
  ])('%s kodunu JsError metninden ayırır', async (code) => {
    const { NoseError } = await import('./session');
    const cause = new Error(`${code}: Geçersiz girdi: ayrıntı.`);
    const error = new NoseError(cause);
    expect(error).toBeInstanceOf(Error);
    expect(error).toMatchObject({ name: 'NoseError', code, message: 'Geçersiz girdi: ayrıntı.', cause });
  });

  it('bilinmeyen ve kodsuz hataları internal olarak sunar', async () => {
    const { NoseError } = await import('./session');
    expect(new NoseError(new Error('gelecek_kod: Yeni hata.'))).toMatchObject({ code: 'internal', message: 'Yeni hata.' });
    expect(new NoseError('Yükleme başarısız.')).toMatchObject({ code: 'internal', message: 'Yükleme başarısız.' });
    expect(new NoseError(undefined).code).toBe('internal');
  });

  it('eşzamanlı ve sonraki yüklemeleri tek init ile karşılar, baytları doğrudan geçirir', async () => {
    const { loadNose } = await import('./session');
    let finish: (value: unknown) => void = () => {};
    fakes.init.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const bytes = new Uint8Array([0, 97, 115, 109]);
    const first = loadNose(bytes), second = loadNose(bytes);
    expect(first).toBe(second);
    await Promise.resolve();
    expect(fakes.init).toHaveBeenCalledExactlyOnceWith({ module_or_path: bytes });
    finish({});
    await Promise.all([first, second, loadNose()]);
    await loadNose();
    expect(fakes.init).toHaveBeenCalledTimes(1);
  });

  it('başarısız init sonrasında sonraki çağrıda yeniden dener', async () => {
    const { loadNose, NoseError } = await import('./session');
    fakes.init.mockRejectedValueOnce(new Error('WASM yüklenemedi.'));
    const first = loadNose(), second = loadNose();
    expect(first).toBe(second);
    const failures = await Promise.allSettled([first, second]);
    for (const failure of failures) {
      expect(failure.status).toBe('rejected');
      if (failure.status === 'rejected') expect(failure.reason).toBeInstanceOf(NoseError);
    }
    await loadNose(new Uint8Array([0]));
    expect(fakes.init).toHaveBeenCalledTimes(2);
  });

  it('uygulamayla sunulan WASM dosyasını kullanır', async () => {
    const { loadNose } = await import('./session');
    await loadNose();
    const argument = fakes.init.mock.calls[0]?.[0] as { module_or_path: unknown };
    expect(argument.module_or_path).toEqual(expect.stringContaining('naso_nose_bg.wasm'));
    expect(argument.module_or_path).not.toMatch(/^https?:\/\//);
  });

  it('constructor, affected ve deform verilerini sırayı koruyarak aktarır', async () => {
    const { createNoseSession } = await import('./session');
    const input = options();
    const session = await createNoseSession(input);
    expect(fakes.construct).toHaveBeenCalledExactlyOnceWith(JSON.stringify(rig), input.glbPositions, input.glbToRig, 3);
    expect(session.affected).toEqual(new Uint32Array([1, 2]));
    const edits = [{ tool: 'tip_projection', value: 1 }] as const;
    expect(session.deform(edits)).toEqual(new Float32Array([1, 0, 0, 0, 1, 0]));
    expect(fakes.deform).toHaveBeenCalledExactlyOnceWith(JSON.stringify(edits));
    session.dispose();
  });

  it('dispose iki kez güvenlidir; sonrasında deform açık hata verir', async () => {
    const { createNoseSession, NoseError } = await import('./session');
    const session = await createNoseSession(options());
    session.dispose();
    session.dispose();
    expect(fakes.free).toHaveBeenCalledTimes(1);
    expect(() => session.deform([])).toThrow(NoseError);
    expect(() => session.deform([])).toThrow('Burun oturumu kapatıldı');
    expect(fakes.deform).not.toHaveBeenCalled();
    expect(session.affected).toEqual(new Uint32Array([1, 2]));
  });

  it.each([null, {}, { ...rig, schema_version: 2 }, { ...rig, template_hash: 'bozuk' }])('geçersiz rig için WASM başlatmadan reddeder (%j)', async (invalid) => {
    const { createNoseSession } = await import('./session');
    await expect(createNoseSession({ ...options(), rig: invalid })).rejects.toMatchObject({ code: 'invalid_rig' });
    expect(fakes.init).not.toHaveBeenCalled();
    expect(fakes.construct).not.toHaveBeenCalled();
  });

  it.each([-1, 0, 1.5, NaN, 0x1_0000_0000])('u32 dışındaki köşe sayısını sarılmadan reddeder (%s)', async (rigVertexCount) => {
    const { createNoseSession } = await import('./session');
    await expect(createNoseSession({ ...options(), rigVertexCount })).rejects.toMatchObject({ code: 'invalid_mapping' });
    expect(fakes.construct).not.toHaveBeenCalled();
  });

  it('constructor ve deform hatalarını kodlarıyla sunar', async () => {
    const { createNoseSession } = await import('./session');
    fakes.construct.mockImplementationOnce(() => { throw new Error('invalid_mapping: Eşleme geçersiz.'); });
    await expect(createNoseSession(options())).rejects.toMatchObject({ code: 'invalid_mapping', message: 'Eşleme geçersiz.' });
    expect(fakes.free).not.toHaveBeenCalled();
    const session = await createNoseSession(options());
    fakes.deform.mockImplementationOnce(() => { throw new Error('unknown_tool: Araç bulunamadı.'); });
    expect(() => session.deform([{ tool: 'yok', value: 1 }])).toThrow(expect.objectContaining({ code: 'unknown_tool', message: 'Araç bulunamadı.' }));
    session.dispose();
  });

  it('affected okunurken hata oluşursa ayrılmış WASM oturumunu bırakır', async () => {
    const { createNoseSession } = await import('./session');
    fakes.affected.mockImplementationOnce(() => { throw new Error('Bellek okunamadı.'); });
    await expect(createNoseSession(options())).rejects.toMatchObject({ code: 'internal' });
    expect(fakes.free).toHaveBeenCalledTimes(1);
  });
});
