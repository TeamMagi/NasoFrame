// @vitest-environment node
import { describe, expect, it } from 'vitest';
import { createDeltaNormals } from './deltaNormals';

const bits = (values: Float32Array) => new Uint32Array(values.buffer, values.byteOffset, values.length);
const faces = new Uint32Array([0, 1, 2, 1, 3, 2, 1, 4, 3]);
const flat = new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 1, 0, 2, 0, 0]);
const curved = new Float32Array([0, 0, 0, 1, 0, 0.4, 0, 1, 0.2, 1, 1, 0, 2, 0, -0.3]);
const original = new Float32Array([0, -0, 1, 0.6, 0, 0.8, 0, 0.6, 0.8, 0, 0, 1, 0, 0, 1]);

describe('delta normaller', () => {
  it.each([flat, curved])('hareket yokken özgün normal bitlerini korur', (positions) => {
    const delta = createDeltaNormals(positions, original, faces, new Uint32Array([0, 3, 4]));
    expect(delta.vertices).toEqual(new Uint32Array([0, 1, 2, 3, 4]));
    expect(bits(delta.update(new Float32Array(positions)))).toEqual(bits(original));
  });

  it.each([flat, curved])('yalnız bir halkayı değiştirir; komşuların bütün yüzlerini kullanır', (positions) => {
    const delta = createDeltaNormals(positions, original, faces, new Uint32Array([0]));
    expect(delta.vertices).toEqual(new Uint32Array([0, 1, 2]));
    const moved = new Float32Array(positions); moved[2] = 1;
    const result = new Float32Array(original);
    const updated = delta.update(moved);
    delta.vertices.forEach((vertex, slot) => result.set(updated.subarray(slot * 3, slot * 3 + 3), vertex * 3));
    for (const vertex of delta.vertices) expect(bits(result.subarray(vertex * 3, vertex * 3 + 3))).not.toEqual(bits(original.subarray(vertex * 3, vertex * 3 + 3)));
    expect(bits(result.subarray(9))).toEqual(bits(original.subarray(9)));
    const all = createDeltaNormals(positions, original, faces, new Uint32Array([0, 1, 2, 3, 4]));
    expect(bits(all.update(moved).subarray(0, 9))).toEqual(bits(updated));
    expect(bits(delta.update(positions))).toEqual(bits(original.subarray(0, 9)));
  });

  it('alan ağırlıklı toplamı ve delta formülünü elle hesapla doğrular', () => {
    const positions = new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 2, 0]);
    const normals = new Float32Array([0, 0, 1, 0.6, 0, 0.8, 0, 0, 1, 0, 0, 1]);
    const delta = createDeltaNormals(positions, normals, new Uint32Array([0, 1, 2, 1, 3, 2]), new Uint32Array([0]));
    const moved = new Float32Array(positions); moved[2] = 1;
    const result = delta.update(moved);
    // İlk yüz (1,1,1), ikinci yüz (0,0,2); köşe 1 toplamı (1,1,3).
    const computed = Math.fround(1 / Math.sqrt(11));
    const computedZ = Math.fround(3 / Math.sqrt(11));
    const x = normals[3]! + computed, y = computed, z = normals[5]! + computedZ - 1;
    const length = Math.hypot(x, y, z);
    expect(result[3]).toBe(Math.fround(x / length));
    expect(result[4]).toBe(Math.fround(y / length));
    expect(result[5]).toBe(Math.fround(z / length));
  });

  it('konum değişse de hesaplanan yön aynıysa özgün normal bitlerine dokunmaz', () => {
    const positions = new Float32Array(flat.subarray(0, 9));
    const delta = createDeltaNormals(positions, original.subarray(0, 9), new Uint32Array([0, 1, 2]), new Uint32Array([0]));
    const moved = new Float32Array(positions); moved[0] = -0.5;
    expect(bits(delta.update(moved))).toEqual(bits(original.subarray(0, 9)));
  });

  it('dikişteki kopyaları birleştirmeden kendi özgün normalleriyle günceller', () => {
    const positions = new Float32Array([...flat.subarray(0, 9), ...flat.subarray(0, 9)]);
    const normals = new Float32Array([0, 0, 1, 0, 0, 1, 0, 0, 1, 0.6, 0, 0.8, 0.6, 0, 0.8, 0.6, 0, 0.8]);
    const delta = createDeltaNormals(positions, normals, new Uint32Array([0, 1, 2, 3, 4, 5]), new Uint32Array([0, 3]));
    const moved = new Float32Array(positions); moved[2] = 1; moved[11] = 1;
    const result = delta.update(moved);
    expect(result.subarray(0, 3)).not.toEqual(result.subarray(9, 12));
    const onlyFirst = createDeltaNormals(positions, normals, new Uint32Array([0, 1, 2, 3, 4, 5]), new Uint32Array([0]));
    expect(onlyFirst.vertices).toEqual(new Uint32Array([0, 1, 2]));
    expect(bits(delta.update(positions))).toEqual(bits(normals));
    const matching = new Float32Array([...normals.subarray(0, 9), ...normals.subarray(0, 9)]);
    const copies = createDeltaNormals(positions, matching, new Uint32Array([0, 1, 2, 3, 4, 5]), new Uint32Array([0, 3])).update(moved);
    expect(bits(copies.subarray(0, 9))).toEqual(bits(copies.subarray(9)));
  });

  it('pürüzsüz dikiş kopyalarını halkaya alır ve iki tarafta aynı yüz kümesinden bit eşit normal üretir', () => {
    const positions = new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0]);
    const normals = new Float32Array([0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1]);
    const delta = createDeltaNormals(positions, normals, new Uint32Array([0, 1, 2, 3, 4, 5]), new Uint32Array([0]));
    expect(delta.vertices).toEqual(new Uint32Array([0, 1, 2, 3, 5]));
    const moved = new Float32Array(positions); moved[2] = 1;
    const result = delta.update(moved);
    expect(bits(result.subarray(3, 6))).toEqual(bits(result.subarray(9, 12)));
    expect(bits(result.subarray(6, 9))).toEqual(bits(result.subarray(12, 15)));
    // Dikiş köşesinin toplamı (1,1,2); yalnız hareket eden yüz kullanılsa (1,1,1) olurdu.
    expect(result[3]).toBe(Math.fround(1 / Math.sqrt(6)));
    expect(result[4]).toBe(Math.fround(1 / Math.sqrt(6)));
    expect(result[5]).toBe(Math.fround(2 / Math.sqrt(6)));
    expect(bits(delta.update(positions))).toEqual(bits(delta.originalNormals));
  });

  it('aynı konumdaki farklı özgün normal bitlerini keskin kenar olarak ayrı tutar', () => {
    const positions = new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0]);
    const normals = new Float32Array([0, 0, 1, 0, 0, 1, 0, 0, 1, 0.6, 0, 0.8, 0.6, 0, 0.8, 0.6, 0, 0.8]);
    const delta = createDeltaNormals(positions, normals, new Uint32Array([0, 1, 2, 3, 4, 5]), new Uint32Array([0, 4]));
    expect(delta.vertices).toEqual(new Uint32Array([0, 1, 2, 3, 4, 5]));
    const moved = new Float32Array(positions); moved[2] = 1;
    const result = delta.update(moved);
    expect(bits(result.subarray(9))).toEqual(bits(normals.subarray(9)));
    expect(result[3]).toBe(Math.fround(1 / Math.sqrt(3)));
    expect(bits(result.subarray(3, 6))).not.toEqual(bits(result.subarray(9, 12)));
    expect(bits(delta.update(positions))).toEqual(bits(normals));
  });

  it('ardışık karelerde çıktı tamponunu yeniden kullanır ve hareketsiz normale özgün bitleri geri yazar', () => {
    const delta = createDeltaNormals(flat, original, faces, new Uint32Array([0]));
    const moved = new Float32Array(flat); moved[2] = 1;
    const output = delta.update(moved);
    expect(bits(output)).not.toEqual(bits(delta.originalNormals));
    expect(delta.update(flat)).toBe(output);
    expect(bits(output)).toEqual(bits(delta.originalNormals));
    expect(delta.update(moved)).toBe(output);
    expect(bits(output)).not.toEqual(bits(delta.originalNormals));
  });

  it('sıfır uzunluktaki sonuçta orijinali korur; dejenere yüzde sonlu kalır', () => {
    const positions = new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0]);
    const normals = new Float32Array([0, 0, 2, 0, 0, 2, 0, 0, 2]);
    const delta = createDeltaNormals(positions, normals, new Uint32Array([0, 1, 2]), new Uint32Array([2]));
    const flipped = new Float32Array(positions); flipped[7] = -1;
    expect(bits(delta.update(flipped))).toEqual(bits(normals));
    const degenerate = createDeltaNormals(new Float32Array(9), normals, new Uint32Array([0, 1, 2]), new Uint32Array([0]));
    expect(bits(degenerate.update(new Float32Array(9)))).toEqual(bits(normals));
    const authored = original.subarray(0, 9);
    const collapsed = createDeltaNormals(positions, authored, new Uint32Array([0, 1, 2]), new Uint32Array([0, 1, 2]));
    expect(bits(collapsed.update(new Float32Array(9)))).toEqual(bits(authored));
  });
});
