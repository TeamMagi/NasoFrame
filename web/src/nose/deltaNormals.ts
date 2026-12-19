/** Tek mesh'in komşuluğu bir kez kurulur; her kare yalnız değişen bölgenin bir halkasını hesaplar. */
export function createDeltaNormals(
  basePositions: Float32Array, originalNormals: Float32Array, triangles: Uint32Array, affected: Uint32Array,
) {
  const positionBits = new Uint32Array(basePositions.buffer, basePositions.byteOffset, basePositions.length);
  const normalBits = new Uint32Array(originalNormals.buffer, originalNormals.byteOffset, originalNormals.length);
  const vertexGroup = new Int32Array(basePositions.length / 3);
  const groups = new Map<string, number>();
  const adjacency: Set<number>[] = [];
  for (let vertex = 0; vertex < vertexGroup.length; vertex++) {
    const i = vertex * 3;
    const key = `${positionBits[i]},${positionBits[i + 1]},${positionBits[i + 2]}|${normalBits[i]},${normalBits[i + 1]},${normalBits[i + 2]}`;
    let group = groups.get(key);
    if (group === undefined) {
      group = groups.size;
      groups.set(key, group);
      adjacency.push(new Set<number>());
    }
    vertexGroup[vertex] = group;
  }
  for (let face = 0; face < triangles.length; face += 3) {
    for (let corner = 0; corner < 3; corner++) adjacency[vertexGroup[triangles[face + corner]!]!]!.add(face);
  }
  const ring = new Set<number>();
  for (const vertex of affected) {
    for (const face of adjacency[vertexGroup[vertex]!]!) {
      for (let corner = 0; corner < 3; corner++) ring.add(vertexGroup[triangles[face + corner]!]!);
    }
  }
  const groupToSlot = new Int32Array(groups.size).fill(-1);
  const faces = new Set<number>();
  let slotCount = 0;
  for (const group of ring) {
    groupToSlot[group] = slotCount++;
    for (const face of adjacency[group]!) faces.add(face);
  }
  const ringFaces = Uint32Array.from([...faces].sort((a, b) => a - b));
  const vertexToSlot = new Int32Array(vertexGroup.length).fill(-1);
  const selected: number[] = [];
  for (let vertex = 0; vertex < vertexGroup.length; vertex++) {
    const slot = groupToSlot[vertexGroup[vertex]!]!;
    vertexToSlot[vertex] = slot;
    if (slot >= 0) selected.push(vertex);
  }
  const vertices = Uint32Array.from(selected);
  // Toplamlar JS sayı duyarlılığında kalır; yalnız normalize edilmiş yön f32'ye yuvarlanır.
  const sums = new Float64Array(slotCount * 3);
  const base = new Float32Array(sums.length);
  const computed = new Float32Array(sums.length);
  const baseBits = new Uint32Array(base.buffer);
  const computedBits = new Uint32Array(computed.buffer);
  const normals = new Float32Array(vertices.length * 3);
  const original = new Float32Array(normals.length);
  const originalBits = new Uint32Array(original.buffer);
  for (let slot = 0; slot < vertices.length; slot++) {
    const source = vertices[slot]! * 3, target = slot * 3;
    originalBits[target] = normalBits[source]!;
    originalBits[target + 1] = normalBits[source + 1]!;
    originalBits[target + 2] = normalBits[source + 2]!;
  }

  function add(slot: number, x: number, y: number, z: number) {
    if (slot < 0) return;
    const i = slot * 3;
    sums[i] = sums[i]! + x;
    sums[i + 1] = sums[i + 1]! + y;
    sums[i + 2] = sums[i + 2]! + z;
  }

  // Her yüz bir kez hesaplanır; dikiş kopyaları aynı grup toplamını kullanır.
  function calculateInto(positions: Float32Array, out: Float32Array) {
    sums.fill(0);
    out.fill(0);
    for (let f = 0; f < ringFaces.length; f++) {
      const face = ringFaces[f]!;
      const va = triangles[face]!, vb = triangles[face + 1]!, vc = triangles[face + 2]!;
      const a = va * 3, b = vb * 3, c = vc * 3;
      const abx = positions[b]! - positions[a]!, aby = positions[b + 1]! - positions[a + 1]!, abz = positions[b + 2]! - positions[a + 2]!;
      const acx = positions[c]! - positions[a]!, acy = positions[c + 1]! - positions[a + 1]!, acz = positions[c + 2]! - positions[a + 2]!;
      const x = aby * acz - abz * acy, y = abz * acx - abx * acz, z = abx * acy - aby * acx;
      const sa = vertexToSlot[va]!, sb = vertexToSlot[vb]!, sc = vertexToSlot[vc]!;
      add(sa, x, y, z);
      if (sb !== sa) add(sb, x, y, z);
      if (sc !== sa && sc !== sb) add(sc, x, y, z);
    }
    for (let i = 0; i < out.length; i += 3) {
      const x = sums[i]!, y = sums[i + 1]!, z = sums[i + 2]!;
      const length = Math.hypot(x, y, z);
      if (length > 0) {
        out[i] = x / length;
        out[i + 1] = y / length;
        out[i + 2] = z / length;
      }
    }
  }
  calculateInto(basePositions, base);

  return { vertices, originalNormals: original, update(positions: Float32Array): Float32Array {
    calculateInto(positions, computed);
    normals.set(original);
    for (let slot = 0; slot < vertices.length; slot++) {
      const i = slot * 3, group = vertexToSlot[vertices[slot]!]! * 3;
      if (computedBits[group] === baseBits[group] && computedBits[group + 1] === baseBits[group + 1] && computedBits[group + 2] === baseBits[group + 2]) continue;
      // Dejenere yüzlerin toplamında tanımlı bir yön bulunmaz.
      if (computed[group] === 0 && computed[group + 1] === 0 && computed[group + 2] === 0) continue;
      const x = original[i]! + (computed[group]! - base[group]!);
      const y = original[i + 1]! + (computed[group + 1]! - base[group + 1]!);
      const z = original[i + 2]! + (computed[group + 2]! - base[group + 2]!);
      const length = Math.hypot(x, y, z);
      if (length > 0 && Number.isFinite(length)) {
        normals[i] = x / length;
        normals[i + 1] = y / length;
        normals[i + 2] = z / length;
      }
    }
    return normals;
  } };
}
