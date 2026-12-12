export type Head = { positions: Float64Array; faces: Uint32Array; normals: Float32Array };

const profile: [number, number][] = [
  [-0.045, 0], [-0.027, 0.002], [-0.016, 0.010], [0, 0.025],
  [0.004, 0.0224], [0.012, 0.0176], [0.025, 0.0109], [0.043, 0.004], [0.060, 0],
];
// Yükseklikler ellipsoide eklenir; üstteki düğümler toplam sırtı düze yakın tutar.

// PCHIP: aynı yöndeki sekantların ağırlıklı harmonik ortalaması aşmayı önler.
// Ekstremumlarda ve sıfır yer değiştirmeye bağlanan uçlarda teğet sıfırdır.
const profileSlopes = profile.map(([y, height], i) => {
  const previous = profile[i - 1], next = profile[i + 1];
  if (!previous || !next) return 0;
  const before = y - previous[0], after = next[0] - y;
  const incoming = (height - previous[1]) / before;
  const outgoing = (next[1] - height) / after;
  if (incoming * outgoing <= 0) return 0;
  const w1 = 2 * after + before, w2 = after + 2 * before;
  return (w1 + w2) / (w1 / incoming + w2 / outgoing);
});

function taper(value: number): number {
  const t = Math.max(0, Math.min(1, value));
  return t * t * (3 - 2 * t);
}

/** Ön yarıdaki analitik yüzey; profil, düğümleri koruyan monoton C1 Hermite eğrisidir. */
export function frontPoint(x: number, y: number): [number, number, number] {
  let height = 0;
  for (let i = 1; i < profile.length; i++) {
    const [y0, h0] = profile[i - 1]!;
    const [y1, h1] = profile[i]!;
    if (y >= y0 && y <= y1) {
      const t = (y - y0) / (y1 - y0);
      const interval = y1 - y0;
      height = (2 * t ** 3 - 3 * t ** 2 + 1) * h0
        + (t ** 3 - 2 * t ** 2 + t) * interval * profileSlopes[i - 1]!
        + (-2 * t ** 3 + 3 * t ** 2) * h1
        + (t ** 3 - t ** 2) * interval * profileSlopes[i]!;
      break;
    }
  }
  // Alt kısım genişleyerek kanatları tabana bağlar; orta hat profili korunur.
  const bridgeWidth = 0.012 + 0.004 * taper(-y / 0.012);
  const bridge = height * Math.exp(-((x / bridgeWidth) ** 2));
  const wings = 0.006 * Math.exp(-(((y + 0.010) / 0.014) ** 2))
    * (Math.exp(-(((x - 0.018) / 0.010) ** 2)) + Math.exp(-(((x + 0.018) / 0.010) ** 2)))
    * (1 - Math.exp(-((x / 0.010) ** 2))) * taper(-y / 0.008);
  const base = 0.095 * Math.sqrt(Math.max(0, 1 - (x / 0.075) ** 2 - (y / 0.11) ** 2));
  // Kompakt C1 destek, ön ve arka yarıların birleşiminde yer değiştirmeyi sıfırlar.
  const support = taper((0.050 - Math.abs(x)) / 0.015)
    * taper((y + 0.060) / 0.015) * taper((0.075 - y) / 0.015);
  return [x, y, base + (bridge + wings) * support];
}

export function generateHead(): Head {
  const latitudeCount = 64;
  const longitudeCount = 64;
  const coordinates: number[] = [0, 0.11, 0];
  // Enlem ekvatora, boylam ön orta hatta yoğunlaşır; dikiş köşesi çoğaltılmaz.
  for (let row = 1; row < latitudeCount; row++) {
    const t = Math.PI * row / latitudeCount;
    const latitude = t + 0.35 * Math.sin(2 * t);
    const y = 0.11 * Math.cos(latitude);
    for (let column = 0; column < longitudeCount; column++) {
      const u = -Math.PI + 2 * Math.PI * column / longitudeCount;
      const longitude = u - 0.82 * Math.sin(u);
      const x = 0.075 * Math.sin(latitude) * Math.sin(longitude);
      let z = 0.095 * Math.sin(latitude) * Math.cos(longitude);
      if (Math.cos(longitude) > 0) {
        // Ekvatorun tam sıfırı tip noktasını kararlı tutar.
        z = frontPoint(x, Math.abs(y) < 1e-16 ? 0 : y)[2];
      }
      coordinates.push(x, Math.abs(y) < 1e-16 ? 0 : y, z);
    }
  }
  const bottom = coordinates.length / 3;
  coordinates.push(0, -0.11, 0);
  const triangles: number[] = [];
  for (let column = 0; column < longitudeCount; column++) {
    const next = (column + 1) % longitudeCount;
    triangles.push(0, 1 + column, 1 + next);
    for (let row = 0; row < latitudeCount - 2; row++) {
      const a = 1 + row * longitudeCount + column;
      const b = 1 + row * longitudeCount + next;
      const c = a + longitudeCount;
      const d = b + longitudeCount;
      triangles.push(a, c, b, b, c, d);
    }
    const last = 1 + (latitudeCount - 2) * longitudeCount;
    triangles.push(last + column, bottom, last + next);
  }
  const positions = Float64Array.from(coordinates, Math.fround);
  const faces = Uint32Array.from(triangles);
  const sums = new Float64Array(positions.length);
  for (let f = 0; f < faces.length; f += 3) {
    const a = faces[f]! * 3, b = faces[f + 1]! * 3, c = faces[f + 2]! * 3;
    const ux = positions[b]! - positions[a]!, uy = positions[b + 1]! - positions[a + 1]!, uz = positions[b + 2]! - positions[a + 2]!;
    const vx = positions[c]! - positions[a]!, vy = positions[c + 1]! - positions[a + 1]!, vz = positions[c + 2]! - positions[a + 2]!;
    const normal = [uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx];
    for (const vertex of [a, b, c]) {
      for (let axis = 0; axis < 3; axis++) sums[vertex + axis] = sums[vertex + axis]! + normal[axis]!;
    }
  }
  const normals = new Float32Array(positions.length);
  for (let i = 0; i < sums.length; i += 3) {
    const length = Math.hypot(sums[i]!, sums[i + 1]!, sums[i + 2]!);
    for (let axis = 0; axis < 3; axis++) normals[i + axis] = sums[i + axis]! / length;
  }
  return { positions, faces, normals };
}
