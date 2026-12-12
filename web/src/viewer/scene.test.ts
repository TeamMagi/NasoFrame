import { describe, expect, it } from 'vitest';
import { Light, Vector3 } from 'three';
import { createScene } from './scene';
import { AXES } from './axes';
import { VIEWER_FOV_DEG } from './views';

describe('Görüntüleyici sahnesi', () => {
  it('kamera +Z üzerinde, orijine bakar', () => {
    const { camera } = createScene();
    expect(camera.position.toArray()).toEqual([0, 0, 0.6]);
    expect(camera.up.toArray()).toEqual([0, 1, 0]);
    expect(camera.fov).toBe(VIEWER_FOV_DEG);
    const direction = camera.getWorldDirection(new Vector3());
    const towardOrigin = camera.position.clone().negate().normalize();
    expect(direction.distanceTo(towardOrigin)).toBeLessThan(1e-10);
  });

  it('ortam ışığını motora bırakır ve her çağrıda bağımsız sahne üretir', () => {
    const first = createScene();
    const second = createScene();
    expect(first.scene.children.some((child) => child instanceof Light)).toBe(false);
    expect(first.scene).not.toBe(second.scene);
    expect(first.camera).not.toBe(second.camera);
  });

  it('eksenler +Y yukarı, +Z ileri, +X kişinin solu ve birim metredir', () => {
    expect(AXES.up).toBe('+Y');
    expect(AXES.forward).toBe('+Z');
    expect(AXES.left).toBe('+X');
    expect(AXES.unit).toBe('m');
    expect(AXES.upVector).toEqual([0, 1, 0]);
    expect(AXES.forwardVector).toEqual([0, 0, 1]);
  });
});
