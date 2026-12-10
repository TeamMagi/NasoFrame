// @vitest-environment node
import { describe, expect, it } from 'vitest';
import { evaluateLicenseExpression, licenseFromManifest } from './check-licenses.mjs';

describe('Lisans ifadeleri', () => {
  it.each([
    ['MIT', false, true],
    ['MIT OR GPL-3.0', false, true],
    ['MIT AND GPL-3.0', false, false],
    ['(MIT)', false, true],
    ['MIT,', false, false],
    ["'MIT'", false, false],
    ['MIT /', false, false],
    ['MIT WITH OR', false, false],
    ['MIT WITH AND', false, false],
    ['MIT WITH WITH', false, false],
    ['MIT WITH (', false, false],
    ['MIT WITH )', false, false],
    ['(MIT OR Apache-2.0) WITH Foo', false, false],
    ['(MIT) WITH Foo', false, false],
    ['MIT WITH Foo', false, false],
    ['Apache-2.0 WITH LLVM-exception', false, false],
    ['MIT-0', true, true],
    ['MIT-0', false, false],
    ['toString', true, false],
    ['', false, false],
    ['  ', false, false],
    ['BİLİNMİYOR', false, false],
  ])('%s (dev=%s) için kabul=%s', (expression, devOnly, ok) => {
    expect(evaluateLicenseExpression(expression, devOnly).ok).toBe(ok);
  });

  it.each(['MIT-0 OR MIT', 'MIT OR MIT-0'])('istisnasız dalı uyarısız geçirir: %s', (expression) => {
    expect(evaluateLicenseExpression(expression, true)).toEqual({ ok: true, warnings: [] });
  });

  it.each(['MIT,', "'MIT'", 'MIT /', 'MIT WITH OR', '(MIT OR Apache-2.0) WITH Foo'])(
    'geçersiz sözdizimini bildirir: %s',
    (expression) => {
      expect(evaluateLicenseExpression(expression, false).warnings.join(' ')).toContain('çözümlenemedi');
    },
  );
});

describe('Manifest lisansı', () => {
  it('boş license.type için licenses yedeğini kullanır', () => {
    expect(licenseFromManifest({ license: { type: '  ' }, licenses: [{ type: 'MIT' }] })).toBe('MIT');
  });

  it.each([{}, { license: '' }, { license: { type: '  ' } }, { licenses: [{ type: ' ' }] }])(
    'lisans yoksa boş dize yerine null döndürür: %j',
    (manifest) => {
      expect(licenseFromManifest(manifest)).toBeNull();
    },
  );
});
