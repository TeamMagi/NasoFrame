// @vitest-environment node
import { expect, it } from 'vitest';
import { generateHead } from './head';

it('deterministik, float32 ile tam temsil edilebilir ve burunda sık bir ağ üretir', () => {
  const head = generateHead(), again = generateHead();
  expect(head.positions.length / 3).toBeGreaterThanOrEqual(3000);
  expect(head.positions.length / 3).toBeLessThanOrEqual(5000);
  expect(new Uint8Array(head.positions.buffer)).toEqual(new Uint8Array(again.positions.buffer));
  expect(head.faces).toEqual(again.faces);
  expect(head.normals).toEqual(again.normals);
  let noseCount = 0, maximum = -Infinity, tip = -1;
  for (let i = 0; i < head.positions.length; i += 3) {
    const x = head.positions[i]!, y = head.positions[i + 1]!, z = head.positions[i + 2]!;
    for (const value of [x, y, z]) expect(Object.is(Math.fround(value), value)).toBe(true);
    if (Math.abs(x) < 0.031 && y > -0.034 && y < 0.049 && z > 0.075) noseCount++;
    if (z > maximum) { maximum = z; tip = i; }
    expect(Math.hypot(head.normals[i]!, head.normals[i + 1]!, head.normals[i + 2]!)).toBeCloseTo(1, 6);
  }
  expect(noseCount).toBeGreaterThanOrEqual(300);
  expect(head.positions[tip]).toBe(0);
  expect(head.positions[tip + 1]).toBe(0);
  expect(maximum).toBeGreaterThan(0.119);
});

it('dejenere olmayan, kapalı, dışa sarılmış üçgenlerden oluşur', () => {
  const { positions: p, faces } = generateHead();
  const edges = new Map<string, { count: number; direction: number }>();
  let volume6 = 0;
  for (let f = 0; f < faces.length; f += 3) {
    const ids = [faces[f]!, faces[f + 1]!, faces[f + 2]!];
    for (let i = 0; i < 3; i++) {
      const a = ids[i]!, b = ids[(i + 1) % 3]!;
      expect(a).toBeLessThan(p.length / 3);
      const key = `${Math.min(a, b)}:${Math.max(a, b)}`;
      const edge = edges.get(key) ?? { count: 0, direction: 0 };
      edge.count++; edge.direction += a < b ? 1 : -1;
      edges.set(key, edge);
    }
    const a = ids[0]! * 3, b = ids[1]! * 3, c = ids[2]! * 3;
    const ux = p[b]! - p[a]!, uy = p[b + 1]! - p[a + 1]!, uz = p[b + 2]! - p[a + 2]!;
    const vx = p[c]! - p[a]!, vy = p[c + 1]! - p[a + 1]!, vz = p[c + 2]! - p[a + 2]!;
    const nx = uy * vz - uz * vy, ny = uz * vx - ux * vz, nz = ux * vy - uy * vx;
    expect(Math.hypot(nx, ny, nz)).toBeGreaterThan(1e-12);
    volume6 += p[a]! * nx + p[a + 1]! * ny + p[a + 2]! * nz;
  }
  for (const edge of edges.values()) expect(edge).toEqual({ count: 2, direction: 0 });
  expect(volume6 / 6).toBeGreaterThan(0);
  expect(p.length / 3 - edges.size + faces.length / 3).toBe(2);
});
