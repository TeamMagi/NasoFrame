import type { CameraPose } from './views';

function spherical(pose: CameraPose) {
  const x = pose.position[0] - pose.target[0];
  const y = pose.position[1] - pose.target[1];
  const z = pose.position[2] - pose.target[2];
  const horizontal = Math.hypot(x, z);
  return {
    distance: Math.hypot(x, y, z),
    horizontal,
    azimuth: Math.atan2(x, z),
    elevation: Math.atan2(y, horizontal),
  };
}

function mix(a: number, b: number, t: number) {
  return a + (b - a) * t;
}

export function interpolatePose(from: CameraPose, to: CameraPose, t: number): CameraPose {
  // Uçları kopyalayarak hem tam eşitliği hem çağıranın verilerini koruruz.
  if (t <= 0) return { position: [...from.position], target: [...from.target], up: [...from.up] };
  if (t >= 1) return { position: [...to.position], target: [...to.target], up: [...to.up] };
  const eased = t * t * (3 - 2 * t);
  const start = spherical(from);
  const end = spherical(to);
  // Kutupta azimut belirsizdir; diğer ucun meridyenini koruruz.
  const startPole = start.horizontal <= start.distance * 1e-6;
  const endPole = end.horizontal <= end.distance * 1e-6;
  const startAzimuth = startPole ? end.azimuth : start.azimuth;
  const endAzimuth = endPole ? startAzimuth : end.azimuth;
  const difference = endAzimuth - startAzimuth;
  const shortest = Math.atan2(Math.sin(difference), Math.cos(difference));
  const azimuth = startAzimuth + shortest * eased;
  const elevation = mix(start.elevation, end.elevation, eased);
  const distance = mix(start.distance, end.distance, eased);
  const target: CameraPose['target'] = [
    mix(from.target[0], to.target[0], eased),
    mix(from.target[1], to.target[1], eased),
    mix(from.target[2], to.target[2], eased),
  ];
  const up: CameraPose['up'] = [
    mix(from.up[0], to.up[0], eased),
    mix(from.up[1], to.up[1], eased),
    mix(from.up[2], to.up[2], eased),
  ];
  const upLength = Math.hypot(...up);
  // Karşıt yukarı vektörlerinde orta noktadaki sıfır vektöründen kaçınırız.
  const safeUp: CameraPose['up'] = upLength > 1e-10
    ? [up[0] / upLength, up[1] / upLength, up[2] / upLength]
    : [...from.up];
  return {
    position: [
      target[0] + distance * Math.cos(elevation) * Math.sin(azimuth),
      target[1] + distance * Math.sin(elevation),
      target[2] + distance * Math.cos(elevation) * Math.cos(azimuth),
    ],
    target,
    up: safeUp,
  };
}
