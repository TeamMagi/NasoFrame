import type { ViewLabel } from '@contracts/ViewLabel';

export const VIEW_ORDER: readonly ViewLabel[] = ['front', 'left_oblique', 'right_oblique', 'left_profile', 'right_profile', 'basal'];
export interface ModelBounds { center: readonly [number, number, number]; radius: number }
export interface CameraPose { position: [number, number, number]; target: [number, number, number]; up: [number, number, number] }
export const VIEWER_FOV_DEG = 20;
export const BASAL_ELEVATION_DEG = -65;
export const OBLIQUE_AZIMUTH_DEG = 45;

export function viewDirection(view: ViewLabel): [number, number, number] {
  const azimuth: Record<ViewLabel, number> = { front: 0, left_oblique: 45, right_oblique: -45, left_profile: 90, right_profile: -90, basal: 0 };
  const a = azimuth[view] * Math.PI / 180;
  const elevation = (view === 'basal' ? BASAL_ELEVATION_DEG : 0) * Math.PI / 180;
  return [Math.sin(a) * Math.cos(elevation), Math.sin(elevation), Math.cos(a) * Math.cos(elevation)];
}

export function cameraPose(view: ViewLabel, bounds: ModelBounds, aspect: number, fovDeg = VIEWER_FOV_DEG): CameraPose {
  const safeAspect = Number.isFinite(aspect) && aspect > 0 ? aspect : 1;
  const radius = Number.isFinite(bounds.radius) && bounds.radius > 0 ? bounds.radius : 0.15;
  const fov = Number.isFinite(fovDeg) && fovDeg > 0 && fovDeg < 180 ? fovDeg : VIEWER_FOV_DEG;
  const vertical = fov * Math.PI / 360;
  const horizontal = Math.atan(Math.tan(vertical) * safeAspect);
  const distance = 1.08 * radius / Math.sin(Math.min(vertical, horizontal));
  const direction = viewDirection(view);
  const target: [number, number, number] = [...bounds.center];
  return { position: [target[0] + distance * direction[0], target[1] + distance * direction[1], target[2] + distance * direction[2]], target, up: [0, 1, 0] };
}
