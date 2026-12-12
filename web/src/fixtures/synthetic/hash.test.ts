// @vitest-environment node
import { expect, it } from 'vitest';
import { templateHash } from './hash';

it('boş akış FNV-1a başlangıç değeridir', () => {
  expect(templateHash(new Float64Array(), new Uint32Array())).toBe('cbf29ce484222325');
});

it('f64 koordinatlarını u32 indekslerinden önce little-endian besler', () => {
  // Bağımsız bayt vektörü: f64(1) = 00 00 00 00 00 00 f0 3f; u32 = 04 03 02 01.
  const bytes = [0, 0, 0, 0, 0, 0, 240, 63, 4, 3, 2, 1];
  let expected = 14695981039346656037n;
  for (const byte of bytes) expected = ((expected ^ BigInt(byte)) * 1099511628211n) & 18446744073709551615n;
  expect(expected.toString(16)).toBe('da8b0f73aeeaa81c');
  expect(templateHash(new Float64Array([1]), new Uint32Array([0x01020304]))).toBe(expected.toString(16).padStart(16, '0'));
  expect(templateHash(new Float64Array([1]), new Uint32Array([0x04030201]))).not.toBe(expected.toString(16));
});
