import { describe, expect, it } from 'vitest';
import { interpolatePose } from './transition';
import type { CameraPose } from './views';

function pose(azimuth: number, elevation: number, distance: number, target: CameraPose['target'] = [0, 0, 0]): CameraPose {
  const az = azimuth * Math.PI / 180;
  const el = elevation * Math.PI / 180;
  return {
    position: [
      target[0] + distance * Math.cos(el) * Math.sin(az),
      target[1] + distance * Math.sin(el),
      target[2] + distance * Math.cos(el) * Math.cos(az),
    ],
    target,
    up: [0, 1, 0],
  };
}

function distance(value: CameraPose) {
  return Math.hypot(...value.position.map((coordinate, i) => coordinate - (value.target[i] ?? 0)));
}

describe('Küresel kamera geçişi', () => {
  it('uçları tam korur, zamanı sınırlar ve girdileri paylaşmaz', () => {
    const from = pose(0, 0, 3);
    const to = pose(90, -65, 5, [1, 2, 3]);
    expect(interpolatePose(from, to, -1)).toEqual(from);
    expect(interpolatePose(from, to, 0)).toEqual(from);
    expect(interpolatePose(from, to, 1)).toEqual(to);
    expect(interpolatePose(from, to, 2)).toEqual(to);
    const result = interpolatePose(from, to, 0);
    result.position[0] = 100;
    result.target[0] = 100;
    result.up[0] = 100;
    expect(from).toEqual(pose(0, 0, 3));
  });

  it.each([
    [pose(-90, 0, 3), pose(90, 0, 3)],
    [pose(170, 60, 3, [1, 2, 3]), pose(-170, -65, 7, [4, -2, 8])],
    [pose(0, -65, 8), pose(90, 25, 2)],
  ])('her adımda hedeften en az uçların küçük uzaklığı kadar uzakta kalır', (from, to) => {
    const minimum = Math.min(distance(from), distance(to));
    for (let step = 0; step <= 100; step++) {
      expect(distance(interpolatePose(from, to, step / 100))).toBeGreaterThanOrEqual(minimum - 1e-12);
    }
  });

  it('±180° sınırında azimutu kısa yoldan geçirir', () => {
    for (const [start, end] of [[170, -170], [-170, 170]]) {
      if (start === undefined || end === undefined) throw new Error('Eksik test açısı');
      const middle = interpolatePose(pose(start, 0, 4), pose(end, 0, 4), 0.5);
      expect(middle.position[0]).toBeCloseTo(0, 12);
      expect(middle.position[2]).toBeCloseTo(-4, 12);
    }
  });

  it.each([90, -90, 89.99999, -89.99999])('kutupla (%s°) iki yönde geçişte diğer ucun meridyenini korur', (elevation) => {
    const rear = pose(180, 20, 3, [1, 2, 3]);
    const pole = pose(0, elevation, 7, [4, -2, 8]);
    if (Math.abs(elevation) === 90) {
      pole.position[0] = pole.target[0];
      pole.position[2] = pole.target[2];
    }
    for (const [from, to] of [[rear, pole], [pole, rear]]) {
      if (!from || !to) throw new Error('Eksik test pozu');
      for (const t of [0.1, 0.25, 0.5, 0.75, 0.9]) {
        const result = interpolatePose(from, to, t);
        const x = result.position[0] - result.target[0];
        const z = result.position[2] - result.target[2];
        expect(Math.atan2(x, -z)).toBeCloseTo(0, 12);
        expect(z).toBeLessThan(0);
      }
    }
  });

  it('başlangıç ve bitişte yavaşlar; uzaklık ve yüksekliği de yumuşatır', () => {
    const from = pose(0, 0, 2);
    const to = pose(90, -60, 6);
    const early = interpolatePose(from, to, 0.1);
    const middle = interpolatePose(from, to, 0.5);
    const late = interpolatePose(from, to, 0.9);
    expect(distance(early)).toBeCloseTo(2 + 4 * 0.028);
    expect(distance(middle)).toBeCloseTo(4);
    expect(distance(late)).toBeCloseTo(6 - 4 * 0.028);
    expect(Math.atan2(middle.position[0], middle.position[2])).toBeCloseTo(Math.PI / 4);
    expect(Math.asin(middle.position[1] / 4)).toBeCloseTo(-Math.PI / 6);
  });
});
