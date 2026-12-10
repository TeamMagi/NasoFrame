import { Color, DirectionalLight, HemisphereLight, PerspectiveCamera, Scene } from 'three';
import { AXES } from './axes';

export function createScene(): { scene: Scene; camera: PerspectiveCamera } {
  const scene = new Scene();
  scene.background = new Color('#eef0f3');
  const camera = new PerspectiveCamera(35, 1, 0.01, 10);
  camera.up.set(...AXES.upVector);
  camera.position.set(0, 0, AXES.cameraDistance);
  camera.lookAt(0, 0, 0);
  scene.add(new HemisphereLight(0xffffff, 0x697281, 2));
  const keyLight = new DirectionalLight(0xffffff, 3);
  keyLight.position.set(0.3, 0.5, 0.6);
  scene.add(keyLight);
  return { scene, camera };
}
