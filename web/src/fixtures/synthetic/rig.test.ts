// @vitest-environment node
import { expect, it } from 'vitest';
import reference from '../../../../docs/contracts/rig/flame2023_open.rig.json';
import tiny from '../../../../docs/contracts/rig/synthetic_tiny42.rig.json';
import type { SurfacePoint } from '@contracts/SurfacePoint';
import { isRecord } from '../../contracts/examples';
import { isRig, isSurfacePoint, isToolDef, isAxisDef, isPivotDef, isUnit } from '../../contracts/rig';
import { generateHead } from './head';
import { generateRig } from './rig';
import { templateHash } from './hash';

const head = generateHead();
const rig = generateRig(head);
const position = (point: SurfacePoint) => [0, 1, 2].map((axis) =>
  point.vertices.reduce((sum, vertex, index) => sum + head.positions[3 * vertex + axis]! * point.bary[index]!, 0));

it('geçerli, deterministik bir rig ve GLB ile ortak şablon özeti üretir', () => {
  expect(isRig(rig)).toBe(true);
  expect(isRig(reference)).toBe(true);
  expect(isRig(tiny)).toBe(true);
  expect(generateRig(head)).toEqual(rig);
  expect(rig.template_hash).toBe(templateHash(head.positions, head.faces));
});

it('landmark ve araç adlarını Rust sabitleriyle karşılaştırır', async () => {
  const moduleName: string = 'node:fs';
  const fs: unknown = await import(moduleName);
  function canRead(value: unknown): value is { readFileSync(path: URL, encoding: 'utf8'): string } {
    return isRecord(value) && typeof value.readFileSync === 'function';
  }
  if (!canRead(fs)) throw new Error('Rust sözleşmesi için dosya okuyucu bulunamadı.');
  const source = fs.readFileSync(new URL('../../../../crates/facemodel/src/rig/mod.rs', import.meta.url), 'utf8');
  const names = (constant: string) => {
    const block = new RegExp(`pub const ${constant}:[\\s\\S]*?= \\[([\\s\\S]*?)\\];`).exec(source)?.[1];
    if (!block) throw new Error(`Rust sabiti bulunamadı: ${constant}`);
    return [...block.matchAll(/"([a-z_]+)"/g)].map((match) => match[1]!);
  };
  expect(Object.keys(rig.landmarks).sort()).toEqual(names('REQUIRED_LANDMARKS').sort());
  expect(rig.tools.map((tool) => tool.name)).toEqual(names('TOOL_NAMES'));
});

it('barycentric noktaları, anatomik sıra ve kanat yönleri tutarlıdır', () => {
  for (const point of Object.values(rig.landmarks)) {
    expect(point.bary.every((weight) => weight >= 0)).toBe(true);
    expect(Math.abs(point.bary.reduce((sum, weight) => sum + weight, 0) - 1)).toBeLessThanOrEqual(1e-12);
    expect(point.vertices).toEqual(Array.from(head.faces.slice(point.face * 3, point.face * 3 + 3)));
  }
  const order = ['glabella', 'nasion', 'rhinion', 'supratip', 'pronasale', 'columella', 'subnasale', 'labrale_superius'];
  for (let i = 1; i < order.length; i++) {
    expect(position(rig.landmarks[order[i - 1]!]!)[1]).toBeGreaterThan(position(rig.landmarks[order[i]!]!)[1]!);
  }
  const tip = position(rig.landmarks.pronasale!);
  const maxZ = Math.max(...head.positions.filter((_, i) => i % 3 === 2));
  expect(tip[2]).toBeCloseTo(maxZ, 8);
  for (const [name, point] of Object.entries(rig.landmarks)) {
    if (name !== 'pronasale') expect(tip[2]).toBeGreaterThan(position(point)[2]!);
  }
  const left = position(rig.landmarks.alar_left!), right = position(rig.landmarks.alar_right!);
  expect(left[0]).toBeGreaterThan(0);
  expect(right[0]).toBeLessThan(0);
  expect(left[0]! - right[0]!).toBeGreaterThanOrEqual(0.034);
  expect(left[0]! - right[0]!).toBeLessThanOrEqual(0.040);
  const creaseLeft = position(rig.landmarks.alar_crease_left!), creaseRight = position(rig.landmarks.alar_crease_right!);
  expect(creaseLeft[0]).toBeGreaterThan(left[0]!);
  expect(creaseRight[0]).toBeLessThan(right[0]!);
  expect(creaseLeft[2]).toBeLessThan(left[2]!);
  expect(creaseRight[2]).toBeLessThan(right[2]!);
});

it('araçların sabit alanları sözleşmeyle aynı, ağırlıkları sınırlı ve köşeleri sıralıdır', () => {
  rig.tools.forEach((tool, index) => {
    const expected = reference.tools[index]!;
    const fields: ('name' | 'unit' | 'min' | 'max' | 'pivot' | 'axis')[] = ['name', 'unit', 'min', 'max', 'pivot', 'axis'];
    for (const field of fields) expect(tool[field]).toEqual(expected[field]);
    expect(tool.weights).toHaveLength(tool.vertices.length);
    expect(tool.weights.some((weight) => weight === 1)).toBe(true);
    expect(tool.weights.some((weight) => weight > 0 && weight < 1)).toBe(true);
    tool.vertices.forEach((vertex, i) => {
      expect(vertex).toBeLessThan(head.positions.length / 3);
      if (i > 0) expect(vertex).toBeGreaterThan(tool.vertices[i - 1]!);
      expect(tool.weights[i]).toBeGreaterThan(0);
      expect(tool.weights[i]).toBeLessThanOrEqual(1);
      expect(head.positions[3 * vertex + 2]).toBeGreaterThan(0);
    });
  });
  for (const vertex of rig.landmarks.subnasale!.vertices) expect(rig.tools[2]!.vertices).not.toContain(vertex);
});

it('korumalar yanlış birleşim şekillerini ve bozuk sayıları reddeder', () => {
  for (const value of [null, [], {}, { landmark: 4 }, { landmark: 'a', centroid: true }, { landmark: 'a', fixed: [1, 0, 0] }]) expect(isPivotDef(value)).toBe(false);
  for (const value of [null, [], {}, { fixed: [1, 2] }, { fixed: [0, 0, 0] }, { fixed: [1, NaN, 0] },
    { between: { from: 'a' } }, { between: { from: 'a', to: 'b', extra: true } }, { fixed: [1, 0, 0], between: { from: 'a', to: 'b' } }]) expect(isAxisDef(value)).toBe(false);
  for (const value of ['normal', 'lateral_x', { fixed: [0, 0, 1] }, { between: { from: 'a', to: 'b' } }]) expect(isAxisDef(value)).toBe(true);
  expect(isPivotDef('centroid')).toBe(true);
  expect(isUnit('radian')).toBe(false);
  expect(isSurfacePoint({ face: 0, vertices: [0, 1, 2], bary: [-0.1, 0.5, 0.6] })).toBe(false);
  expect(isSurfacePoint({ face: 0, vertices: [0, 1, 2], bary: [0, 0, 0] })).toBe(false);
  expect(isToolDef({ ...rig.tools[0], weights: [NaN] })).toBe(false);
  expect(isToolDef({ ...rig.tools[0], vertices: [2, 1], weights: [1, 1] })).toBe(false);
  expect(isRig({ ...rig, schema_version: 2 })).toBe(false);
  expect(isRig({ ...rig, template_hash: 'bozuk' })).toBe(false);
});
