// @vitest-environment node
import { expect, it } from 'vitest';
import { frontPoint, generateHead } from './head';

it('deterministik, float32 ile tam temsil edilebilir ve burunda sık bir ağ üretir', () => {
  const head = generateHead(), again = generateHead();
  expect(head.positions.length / 3).toBe(4034);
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
  expect(maximum).toBeLessThan(0.121);
  expect(maximum - 0.095).toBeCloseTo(0.025, 6);
});

it('profil düğümlerini aşmadan korur ve her düğümde C1 süreklidir', () => {
  const nodes: [number, number][] = [
    [-0.045, 0], [-0.027, 0.002], [-0.016, 0.010], [0, 0.025],
    [0.004, 0.0224], [0.012, 0.0176], [0.025, 0.0109], [0.043, 0.004], [0.060, 0],
  ];
  // Kanatlar orta hatta sıfırdır; ellipsoid çıkarılınca yalnız profil kalır.
  const heightAt = (y: number) => frontPoint(0, y)[2] - 0.095 * Math.sqrt(1 - (y / 0.11) ** 2);
  for (const [y, height] of nodes) {
    expect(heightAt(y)).toBeCloseTo(height, 12);
    const step = 1e-7;
    const incoming = (heightAt(y) - heightAt(y - step)) / step;
    const outgoing = (heightAt(y + step) - heightAt(y)) / step;
    expect(Math.abs(incoming - outgoing)).toBeLessThan(0.001);
    if (y === -0.045 || y === 0 || y === 0.060) {
      expect(Math.abs(incoming)).toBeLessThan(0.001);
      expect(Math.abs(outgoing)).toBeLessThan(0.001);
    } else {
      expect(Math.abs(incoming)).toBeGreaterThan(0.05);
    }
  }
  for (let i = 1; i < nodes.length; i++) {
    const [y0, h0] = nodes[i - 1]!, [y1, h1] = nodes[i]!;
    let previous = h0;
    for (let sample = 1; sample <= 40; sample++) {
      const height = heightAt(y0 + (y1 - y0) * sample / 40);
      expect(height).toBeGreaterThanOrEqual(Math.min(h0, h1) - 1e-12);
      expect(height).toBeLessThanOrEqual(Math.max(h0, h1) + 1e-12);
      expect((height - previous) * Math.sign(h1 - h0)).toBeGreaterThanOrEqual(-1e-12);
      previous = height;
    }
  }
});

it('nasion ile uç arasındaki ardışık orta hat köşelerinde eğim basamaklanmaz', () => {
  const { positions } = generateHead();
  const midline: { y: number; z: number }[] = [];
  for (let i = 0; i < positions.length; i += 3) {
    const x = positions[i]!, y = positions[i + 1]!, z = positions[i + 2]!;
    if (x === 0 && y >= 0.004 && y <= 0.043 && z > 0) midline.push({ y, z });
  }
  expect(midline.length).toBeGreaterThanOrEqual(12);
  const slopes = midline.slice(1).map((point, i) => {
    const previous = midline[i]!;
    expect(previous.y).toBeGreaterThan(point.y);
    return (point.z - previous.z) / (previous.y - point.y);
  });
  const directions = slopes.slice(1)
    .map((slope, i) => slope - slopes[i]!)
    .filter((change) => Math.abs(change) > 0.03)
    .map(Math.sign);
  const reversals = directions.slice(1).filter((direction, i) => direction !== directions[i]).length;
  expect(reversals).toBeLessThanOrEqual(1);
  // Toplam yüzey de düze yakın kalır; küçük salınımlar birikerek tümsek oluşturamaz.
  expect(Math.min(...slopes)).toBeGreaterThan(0.6);
  expect(Math.max(...slopes) - Math.min(...slopes)).toBeLessThan(0.05);
});

it('burun kanatlarını geniş bir kökle tabana bağlar', () => {
  for (const y of [-0.018, -0.014, -0.010, -0.006]) {
    let previous = frontPoint(0, y)[2];
    for (let sample = 1; sample <= 28; sample++) {
      const x = sample * 0.001;
      const z = frontPoint(x, y)[2];
      expect(frontPoint(-x, y)[2]).toBeCloseTo(z, 12);
      // Orta hattan kanada giderken arada ayrı bir tümseğe açılan çukur olmamalı.
      expect(z).toBeLessThanOrEqual(previous);
      previous = z;
    }
  }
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
