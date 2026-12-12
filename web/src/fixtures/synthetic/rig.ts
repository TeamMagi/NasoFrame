import type { Rig } from '@contracts/Rig';
import type { SurfacePoint } from '@contracts/SurfacePoint';
import type { ToolDef } from '@contracts/ToolDef';
import { frontPoint, type Head } from './head';
import { templateHash } from './hash';

export const LANDMARK_NAMES = [
  'glabella', 'nasion', 'rhinion', 'supratip', 'pronasale', 'columella', 'subnasale',
  'labrale_superius', 'alar_left', 'alar_right', 'alar_crease_left', 'alar_crease_right',
];

type Vec3 = [number, number, number];
const sub = (a: Vec3, b: Vec3): Vec3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const dot = (a: Vec3, b: Vec3) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const at = (head: Head, index: number): Vec3 => [head.positions[3 * index]!, head.positions[3 * index + 1]!, head.positions[3 * index + 2]!];

/** İç izdüşüm ile üç kenarın en yakın noktalarını karşılaştırır. */
function closestPoint(head: Head, target: Vec3): SurfacePoint {
  let bestDistance = Infinity;
  let best: SurfacePoint | undefined;
  for (let f = 0; f < head.faces.length; f += 3) {
    const vertices: Vec3 = [head.faces[f]!, head.faces[f + 1]!, head.faces[f + 2]!];
    const points = vertices.map((vertex) => at(head, vertex));
    const a = points[0]!, b = points[1]!, c = points[2]!;
    const ab = sub(b, a), ac = sub(c, a), ap = sub(target, a);
    const aa = dot(ab, ab), bb = dot(ab, ac), cc = dot(ac, ac);
    const determinant = aa * cc - bb * bb;
    const v = (cc * dot(ap, ab) - bb * dot(ap, ac)) / determinant;
    const w = (aa * dot(ap, ac) - bb * dot(ap, ab)) / determinant;
    const candidates: Vec3[] = [];
    if (v >= 0 && w >= 0 && v + w <= 1) candidates.push([1 - v - w, v, w]);
    for (const [start, end] of [[0, 1], [1, 2], [2, 0]]) {
      const edge = sub(points[end!]!, points[start!]!);
      const t = Math.max(0, Math.min(1, dot(sub(target, points[start!]!), edge) / dot(edge, edge)));
      const bary: Vec3 = [0, 0, 0];
      bary[start!] = 1 - t;
      bary[end!] = t;
      candidates.push(bary);
    }
    for (const bary of candidates) {
      const point: Vec3 = [0, 0, 0];
      for (let axis = 0; axis < 3; axis++) {
        point[axis] = bary[0] * a[axis]! + bary[1] * b[axis]! + bary[2] * c[axis]!;
      }
      const delta = sub(point, target);
      const distance = dot(delta, delta);
      if (distance < bestDistance) {
        bestDistance = distance;
        best = { face: f / 3, bary, vertices };
      }
    }
  }
  if (!best) throw new Error('Ölçüm noktası için yüzey bulunamadı.');
  return best;
}

type ToolSpec = Omit<ToolDef, 'vertices' | 'weights'> & {
  core: (x: number, y: number) => boolean;
  falloff: number;
};

// Sınırlar, pivot ve eksenler flame2023_open.rig.json sözleşmesinden aynen alınır.
const specs: ToolSpec[] = [
  { name: 'dorsal_hump', unit: 'mm', min: -4, max: 2, pivot: { landmark: 'rhinion' }, axis: 'normal',
    core: (x, y) => Math.abs(x) < 0.004 && y > 0.020 && y < 0.030, falloff: 0.020 },
  { name: 'tip_projection', unit: 'mm', min: -3, max: 3, pivot: { landmark: 'pronasale' }, axis: { fixed: [0, 0, 1] },
    core: (x, y) => Math.abs(x) < 0.006 && Math.abs(y) < 0.006, falloff: 0.022 },
  { name: 'tip_rotation', unit: 'deg', min: -10, max: 15, pivot: { landmark: 'subnasale' }, axis: 'lateral_x',
    core: (x, y) => Math.abs(x) < 0.007 && y > -0.010 && y < 0.007, falloff: 0.025 },
  { name: 'alar_width', unit: 'mm', min: -4, max: 2, pivot: 'centroid', axis: 'lateral_x',
    core: (x, y) => Math.abs(x) > 0.014 && Math.abs(x) < 0.021 && y > -0.024 && y < -0.013, falloff: 0.014 },
  { name: 'bridge_width', unit: 'mm', min: -3, max: 2, pivot: 'centroid', axis: 'lateral_x',
    core: (x, y) => Math.abs(x) > 0.006 && Math.abs(x) < 0.012 && y > 0.018 && y < 0.038, falloff: 0.016 },
  { name: 'nose_length', unit: 'mm', min: -4, max: 4, pivot: { landmark: 'nasion' }, axis: { between: { from: 'nasion', to: 'pronasale' } },
    core: (x, y) => Math.abs(x) < 0.005 && y > -0.022 && y < 0.004, falloff: 0.026 },
];

export function generateRig(head: Head): Rig {
  const targets: Vec3[] = [
    frontPoint(0, 0.058), frontPoint(0, 0.043), frontPoint(0, 0.025), frontPoint(0, 0.012),
    frontPoint(0, 0), frontPoint(0, -0.016), frontPoint(0, -0.027), frontPoint(0, -0.043),
    frontPoint(0.019, -0.018), frontPoint(-0.019, -0.018),
    frontPoint(0.028, -0.022), frontPoint(-0.028, -0.022),
  ];
  const landmarks: Rig['landmarks'] = {};
  LANDMARK_NAMES.forEach((name, index) => { landmarks[name] = closestPoint(head, targets[index]!); });
  const count = head.positions.length / 3;
  const neighbors = Array.from({ length: count }, () => new Set<number>());
  for (let f = 0; f < head.faces.length; f += 3) {
    const triangle = [head.faces[f]!, head.faces[f + 1]!, head.faces[f + 2]!];
    for (let i = 0; i < 3; i++) {
      const a = triangle[i]!, b = triangle[(i + 1) % 3]!;
      neighbors[a]!.add(b);
      neighbors[b]!.add(a);
    }
  }
  // Analitik nose bölgesi ve sözleşmedeki iki komşuluk halkası.
  const zone = new Set<number>();
  for (let i = 0; i < count; i++) {
    const [x, y, z] = at(head, i);
    if (Math.abs(x) <= 0.031 && y >= -0.034 && y <= 0.049 && z > 0.075) zone.add(i);
  }
  for (let ring = 0; ring < 2; ring++) {
    for (const i of [...zone]) for (const j of neighbors[i]!) zone.add(j);
  }
  const tools = specs.map(({ core, falloff, ...definition }): ToolDef => {
    const excluded = new Set(definition.name === 'tip_rotation' ? landmarks.subnasale!.vertices : []);
    const distance = new Float64Array(count).fill(Infinity);
    const remaining = new Set([...zone].filter((i) => !excluded.has(i)));
    for (const i of remaining) {
      const [x, y, z] = at(head, i);
      if (z > 0.075 && core(x, y)) distance[i] = 0;
    }
    // Çok kaynaklı Dijkstra: yalnız izin verilen bölgede, gerçek kenar uzunlukları.
    while (remaining.size) {
      let nearest = -1, minimum = falloff;
      for (const i of remaining) {
        if (distance[i]! < minimum) { nearest = i; minimum = distance[i]!; }
      }
      if (nearest < 0) break;
      remaining.delete(nearest);
      for (const j of neighbors[nearest]!) {
        if (!remaining.has(j)) continue;
        const length = Math.hypot(...sub(at(head, nearest), at(head, j)));
        distance[j] = Math.min(distance[j]!, minimum + length);
      }
    }
    const vertices: number[] = [], weights: number[] = [];
    for (let i = 0; i < count; i++) {
      if (distance[i]! >= falloff || excluded.has(i)) continue;
      const t = distance[i]! / falloff;
      const weight = 1 - t * t * (3 - 2 * t);
      if (weight > 0) { vertices.push(i); weights.push(weight); }
    }
    if (!weights.includes(1)) throw new Error(`${definition.name}: çekirdek köşe bulunamadı.`);
    return { ...definition, vertices, weights };
  });
  return { schema_version: 1, template_hash: templateHash(head.positions, head.faces), landmarks, tools };
}
