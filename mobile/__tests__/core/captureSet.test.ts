/** @jest-environment node */
import { captureCompletion, createCaptureSet, isView, setPhoto, setVideo } from '../../src/core/captureSet';
import { clinicalViews, tr } from '../../src/i18n/tr';
import { fakeTransport } from './helpers';

describe('çekim seti', () => {
  test('16 rastgele bayttan ayrı kimlikler ve altı boş fotoğraf yuvası oluşturur', async () => {
    const transport = fakeTransport();
    const first = await createCaptureSet(transport);
    const second = await createCaptureSet(transport);
    expect(transport.randomHex).toHaveBeenNthCalledWith(1, 16);
    expect(transport.randomHex).toHaveBeenNthCalledWith(2, 16);
    expect(first.capture_id).toMatch(/^[0-9a-f]{32}$/);
    expect(first.capture_id).not.toBe(second.capture_id);
    expect(first.photos).toEqual({ front: null, left_oblique: null, right_oblique: null, left_profile: null, right_profile: null, basal: null });
    expect(first.video).toBeNull();
    expect(second.photos).not.toBe(first.photos);
  });

  test.each(['', 'abc', 'G'.repeat(32), 'a'.repeat(31)])('bozuk rastgele kimlik reddedilir: %s', async id => {
    const transport = fakeTransport();
    transport.randomHex.mockResolvedValue(id);
    await expect(createCaptureSet(transport)).rejects.toThrow(tr.errors.capture);
  });

  test('klinik sıra ve Türkçe adlar tek kaynaktan gelir', () => {
    expect(tr.capture.views).toBe(clinicalViews);
    expect(clinicalViews.map(view => [view.id, view.name])).toEqual([
      ['front', 'Ön'], ['left_oblique', 'Sol oblik'], ['right_oblique', 'Sağ oblik'],
      ['left_profile', 'Sol profil'], ['right_profile', 'Sağ profil'], ['basal', 'Bazal'],
    ]);
    for (const view of clinicalViews) {
      expect(isView(view.id)).toBe(true);
      expect(view.instruction.trim().length).toBeGreaterThan(0);
    }
    for (const value of [null, '', 'video', 'FRONT', 1]) { expect(isView(value)).toBe(false); }
  });

  test('yalnız ön ve iki profil zorunludur; diğer fotoğraflar ve video isteğe bağlıdır', async () => {
    let set = await createCaptureSet(fakeTransport());
    expect(captureCompletion(set)).toEqual({ complete: false, missingRequired: ['front', 'left_profile', 'right_profile'], recommended: ['left_oblique', 'right_oblique', 'basal'] });
    set = setVideo(set, '/private/clip.mp4', 7);
    expect(captureCompletion(set).complete).toBe(false);
    set = setPhoto(set, 'front', '/private/front.jpg');
    set = setPhoto(set, 'left_profile', '/private/left.jpg');
    expect(captureCompletion(set).missingRequired).toEqual(['right_profile']);
    set = setPhoto(set, 'right_profile', '/private/right.jpg');
    expect(captureCompletion(set)).toEqual({ complete: true, missingRequired: [], recommended: ['left_oblique', 'right_oblique', 'basal'] });
    set = setVideo(set, null);
    expect(captureCompletion(set).complete).toBe(true);
    for (const view of clinicalViews.filter(view => !view.required)) { set = setPhoto(set, view.id, `/private/${view.id}.jpg`); }
    expect(captureCompletion(set).recommended).toEqual([]);
    expect(captureCompletion(setPhoto(set, 'front', null)).missingRequired).toEqual(['front']);
  });

  test('fotoğrafı değiştirmek veya kaldırmak eski seti değiştirmez', async () => {
    const original = await createCaptureSet(fakeTransport());
    const first = setPhoto(original, 'front', '/private/first.jpg');
    const second = setPhoto(first, 'front', '/private/second.jpg');
    const removed = setPhoto(second, 'front', null);
    expect(original.photos.front).toBeNull();
    expect(first.photos.front).toBe('/private/first.jpg');
    expect(second.photos.front).toBe('/private/second.jpg');
    expect(removed.photos.front).toBeNull();
    expect(() => setPhoto(first, 'front', '  ')).toThrow(tr.errors.capture);
    expect(() => setPhoto(first, 'front', '')).toThrow(tr.errors.capture);
  });

  test.each([5, 7.5, 10])('tek video için %s saniye kabul edilir ve yenisi eskisinin yerini alır', async duration => {
    const original = await createCaptureSet(fakeTransport());
    const first = setVideo(original, '/private/first.mp4', 6);
    const second = setVideo(first, '/private/second.mp4', duration);
    expect(original.video).toBeNull();
    expect(first.video).toEqual({ path: '/private/first.mp4', duration: 6 });
    expect(second.video).toEqual({ path: '/private/second.mp4', duration });
    expect(setVideo(second, null).video).toBeNull();
  });

  test.each([0, 4.99, 10.01, NaN, Infinity, -Infinity])('geçersiz video süresi reddedilir: %s', async duration => {
    const set = await createCaptureSet(fakeTransport());
    expect(() => setVideo(set, '/private/clip.mp4', duration)).toThrow(tr.errors.capture);
  });

  test('boş video yolu reddedilir', async () => {
    const set = await createCaptureSet(fakeTransport());
    expect(() => setVideo(set, '', 5)).toThrow(tr.errors.capture);
    expect(() => setVideo(set, '  ', 10)).toThrow(tr.errors.capture);
  });
});
