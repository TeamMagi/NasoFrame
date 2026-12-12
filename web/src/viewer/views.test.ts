// @vitest-environment node
import { describe, expect, it } from 'vitest';
import { Vector3 } from 'three';
import { BASAL_ELEVATION_DEG, cameraPose, VIEW_ORDER, viewDirection, VIEWER_FOV_DEG } from './views';

describe('kamera görünümleri', () => {
  it('yönleri ve aynalı simetriyi korur', () => {
    expect(viewDirection('front')[2]).toBe(1);
    for (const [left, right] of [['left_oblique', 'right_oblique'], ['left_profile', 'right_profile']] as const) {
      const l = viewDirection(left), r = viewDirection(right);
      expect(l[0]).toBeGreaterThan(0); expect(r[0]).toBeLessThan(0);
      expect(l[0]).toBeCloseTo(-r[0]); expect(l[2]).toBeCloseTo(r[2]);
    }
    const basal = viewDirection('basal');
    expect(basal[2]).toBeGreaterThan(0);
    expect(Math.asin(basal[1]) * 180 / Math.PI).toBeCloseTo(BASAL_ELEVATION_DEG);
  });
  it('tüm küreyi farklı en boy oranlarında kadraja alır', () => {
    const center = new Vector3(1, 2, 3), radius = 0.15;
    for (const view of VIEW_ORDER) for (const aspect of [0.5, 1, 2]) {
      const pose = cameraPose(view, { center: [1, 2, 3], radius }, aspect);
      expect(pose.target).toEqual([1, 2, 3]); expect(pose.up).toEqual([0, 1, 0]);
      const camera = new Vector3(...pose.position), forward = center.clone().sub(camera).normalize();
      const right = forward.clone().cross(new Vector3(...pose.up)).normalize();
      const up = right.clone().cross(forward).normalize();
      for (let lat = -4; lat <= 4; lat++) for (let lon = 0; lon < 16; lon++) {
        const latitude = lat * Math.PI / 8, longitude = lon * Math.PI / 8;
        const point = center.clone().add(new Vector3(Math.cos(latitude) * Math.cos(longitude), Math.sin(latitude), Math.cos(latitude) * Math.sin(longitude)).multiplyScalar(radius)).sub(camera);
        const depth = point.dot(forward), halfHeight = depth * Math.tan(VIEWER_FOV_DEG * Math.PI / 360);
        expect(depth).toBeGreaterThan(0); expect(Math.abs(point.dot(up))).toBeLessThanOrEqual(halfHeight);
        expect(Math.abs(point.dot(right))).toBeLessThanOrEqual(halfHeight * aspect);
      }
    }
  });
  it('geçersiz yarıçap ve oran için varsayılanları kullanır', () => {
    expect(cameraPose('front', { center: [0, 0, 0], radius: NaN }, 0)).toEqual(cameraPose('front', { center: [0, 0, 0], radius: 0.15 }, 1));
  });
});
