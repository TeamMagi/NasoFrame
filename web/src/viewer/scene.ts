import { Color, PerspectiveCamera, Scene } from 'three';
import { AXES } from './axes';
import { VIEWER_FOV_DEG } from './views';

export function createScene(): { scene: Scene; camera: PerspectiveCamera } {
  const scene = new Scene();
  scene.background = new Color('#eef0f3');
  const camera = new PerspectiveCamera(VIEWER_FOV_DEG, 1, 0.01, 10);
  camera.up.set(...AXES.upVector);
  camera.position.set(0, 0, AXES.cameraDistance);
  camera.lookAt(0, 0, 0);
  return { scene, camera };
}
