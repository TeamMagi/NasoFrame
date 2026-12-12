type Mesh = { positions: Float64Array; normals: Float32Array; faces: Uint32Array };
const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const align4 = (length: number) => Math.ceil(length / 4) * 4;
const fail = (reason: string): never => { throw new Error(`Geçersiz GLB: ${reason}`); };

export function writeGlb(mesh: Mesh, extras?: Record<string, string>): Uint8Array {
  const count = mesh.positions.length / 3;
  if (!Number.isInteger(count) || count === 0 || mesh.normals.length !== mesh.positions.length || mesh.faces.length % 3 !== 0) {
    throw new Error('GLB için konum, normal veya yüz sayısı geçersiz.');
  }
  const min = [Infinity, Infinity, Infinity], max = [-Infinity, -Infinity, -Infinity];
  const positionLength = mesh.positions.length * 4;
  const normalLength = mesh.normals.byteLength;
  const binaryLength = positionLength + normalLength + mesh.faces.byteLength;
  const binary = new Uint8Array(align4(binaryLength));
  const data = new DataView(binary.buffer);
  mesh.positions.forEach((coordinate, i) => {
    const value = Math.fround(coordinate);
    if (!Number.isFinite(value)) throw new Error('GLB konumları sonlu olmalıdır.');
    min[i % 3] = Math.min(min[i % 3]!, value);
    max[i % 3] = Math.max(max[i % 3]!, value);
    data.setFloat32(i * 4, value, true);
  });
  mesh.normals.forEach((normal, i) => {
    if (!Number.isFinite(normal)) throw new Error('GLB normalleri sonlu olmalıdır.');
    data.setFloat32(positionLength + i * 4, normal, true);
  });
  mesh.faces.forEach((index, i) => {
    if (index >= count) throw new Error('GLB yüz indeksi köşe aralığı dışında.');
    data.setUint32(positionLength + normalLength + i * 4, index, true);
  });
  const document = {
    asset: { version: '2.0', generator: 'NasoFrame sentetik fikstür' },
    scene: 0, scenes: [{ nodes: [0] }], nodes: [{ mesh: 0 }],
    meshes: [{ primitives: [{ attributes: { POSITION: 0, NORMAL: 1 }, indices: 2, mode: 4 }], ...(extras ? { extras } : {}) }],
    buffers: [{ byteLength: binaryLength }],
    bufferViews: [
      { buffer: 0, byteOffset: 0, byteLength: positionLength, target: 34962 },
      { buffer: 0, byteOffset: positionLength, byteLength: normalLength, target: 34962 },
      { buffer: 0, byteOffset: positionLength + normalLength, byteLength: mesh.faces.byteLength, target: 34963 },
    ],
    accessors: [
      { bufferView: 0, componentType: 5126, count, type: 'VEC3', min, max },
      { bufferView: 1, componentType: 5126, count, type: 'VEC3' },
      { bufferView: 2, componentType: 5125, count: mesh.faces.length, type: 'SCALAR' },
    ],
  };
  const json = new TextEncoder().encode(JSON.stringify(document));
  const jsonLength = align4(json.length);
  const bytes = new Uint8Array(12 + 8 + jsonLength + 8 + binary.length);
  const header = new DataView(bytes.buffer);
  header.setUint32(0, 0x46546c67, true);
  header.setUint32(4, 2, true);
  header.setUint32(8, bytes.length, true);
  header.setUint32(12, jsonLength, true);
  header.setUint32(16, 0x4e4f534a, true);
  bytes.fill(0x20, 20, 20 + jsonLength);
  bytes.set(json, 20);
  header.setUint32(20 + jsonLength, binary.length, true);
  header.setUint32(24 + jsonLength, 0x004e4942, true);
  bytes.set(binary, 28 + jsonLength);
  return bytes;
}

/** Tek üçgen primitive içeren, dış kaynaksız GLB alt kümesini okur. */
export function readGlb(bytes: Uint8Array): {
  positions: Float32Array; normals: Float32Array | null; faces: Uint32Array; extras: unknown;
} {
  if (bytes.length < 20) return fail('başlık eksik.');
  const data = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (data.getUint32(0, true) !== 0x46546c67 || data.getUint32(4, true) !== 2) return fail('imza veya sürüm desteklenmiyor.');
  if (data.getUint32(8, true) !== bytes.length || bytes.length % 4 !== 0) return fail('dosya uzunluğu uyuşmuyor.');
  let document: unknown;
  let binary: Uint8Array | undefined;
  let chunkCount = 0;
  for (let offset = 12; offset < bytes.length; chunkCount++) {
    if (offset + 8 > bytes.length) return fail('parça başlığı eksik.');
    const length = data.getUint32(offset, true), type = data.getUint32(offset + 4, true);
    if (length % 4 !== 0 || offset + 8 + length > bytes.length) return fail('parça uzunluğu veya hizası geçersiz.');
    const chunk = bytes.subarray(offset + 8, offset + 8 + length);
    if (chunkCount === 0 && type !== 0x4e4f534a) return fail('ilk parça JSON olmalıdır.');
    if (type === 0x4e4f534a) {
      if (chunkCount !== 0) return fail('JSON parçası yinelenmiş.');
      try { document = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(chunk)); }
      catch { return fail('JSON parçası çözümlenemedi.'); }
    } else if (type === 0x004e4942) {
      if (binary) return fail('BIN parçası yinelenmiş.');
      binary = chunk;
    }
    offset += 8 + length;
  }
  if (!isRecord(document) || !isRecord(document.asset) || document.asset.version !== '2.0' || !binary) return fail('glTF 2.0 belgesi veya BIN parçası eksik.');
  const gltf = document;
  const recordAt = (value: unknown, index: unknown): Record<string, unknown> => {
    if (!Array.isArray(value) || typeof index !== 'number' || !Number.isSafeInteger(index) || index < 0) return fail('tablo indeksi geçersiz.');
    const item: unknown = value[index];
    if (!isRecord(item)) return fail('tablo kaydı eksik.');
    return item;
  };
  const integer = (value: unknown): number => {
    if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0) return fail('uzunluk veya ofset geçersiz.');
    return value;
  };
  const buffer = recordAt(document.buffers, 0);
  const bufferLength = integer(buffer.byteLength);
  if (buffer.uri !== undefined || bufferLength > binary.length || binary.length - bufferLength > 3) return fail('gömülü tampon uzunluğu geçersiz.');
  const mesh = recordAt(document.meshes, 0);
  if (!Array.isArray(document.meshes) || document.meshes.length !== 1 || !Array.isArray(mesh.primitives) || mesh.primitives.length !== 1) return fail('tek mesh ve primitive bekleniyor.');
  const primitive = recordAt(mesh.primitives, 0);
  if (primitive.mode !== undefined && primitive.mode !== 4) return fail('yalnız üçgen modu desteklenir.');
  if (!isRecord(primitive.attributes)) return fail('konum alanı eksik.');
  const binaryView = new DataView(binary.buffer, binary.byteOffset, binary.byteLength);
  const readAccessor = (index: unknown, components: number, componentType: number): number[] => {
    const accessor = recordAt(gltf.accessors, index);
    if (accessor.componentType !== componentType || accessor.type !== (components === 3 ? 'VEC3' : 'SCALAR')
      || accessor.sparse !== undefined || (accessor.normalized !== undefined && accessor.normalized !== false)) return fail('accessor biçimi desteklenmiyor.');
    const view = recordAt(gltf.bufferViews, accessor.bufferView);
    if (view.buffer !== 0) return fail('bufferView gömülü tamponu göstermelidir.');
    const count = integer(accessor.count), start = integer(view.byteOffset ?? 0), length = integer(view.byteLength);
    const relative = integer(accessor.byteOffset ?? 0), stride = integer(view.byteStride ?? components * 4);
    if (stride < components * 4 || stride % 4 !== 0 || start % 4 !== 0 || relative % 4 !== 0
      || start + length > bufferLength || relative + (count ? (count - 1) * stride + components * 4 : 0) > length) return fail('accessor tampon sınırını veya hizasını aşıyor.');
    const result: number[] = [];
    for (let i = 0; i < count; i++) for (let axis = 0; axis < components; axis++) {
      const offset = start + relative + i * stride + axis * 4;
      const value = componentType === 5126 ? binaryView.getFloat32(offset, true) : binaryView.getUint32(offset, true);
      if (!Number.isFinite(value)) return fail('sonlu olmayan koordinat.');
      result.push(value);
    }
    return result;
  };
  const positions = Float32Array.from(readAccessor(primitive.attributes.POSITION, 3, 5126));
  const normals = primitive.attributes.NORMAL === undefined ? null : Float32Array.from(readAccessor(primitive.attributes.NORMAL, 3, 5126));
  const faces = Uint32Array.from(readAccessor(primitive.indices, 1, 5125));
  if (!positions.length || (normals && normals.length !== positions.length) || faces.length % 3 !== 0
    || faces.some((index) => index >= positions.length / 3)) return fail('köşe veya yüz sayısı geçersiz.');
  return { positions, normals, faces, extras: mesh.extras };
}
