import { Box3, LoadingManager, Mesh, Texture, Vector3, type Material, type Object3D, type BufferGeometry } from 'three';
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js';
import { isRecord } from '../contracts/examples';
import type { GeometryResult } from '@contracts/GeometryResult';
import type { ModelBounds } from './views';

export type ModelErrorCode = 'invalid_glb' | 'external_resource' | 'no_mesh' | 'invalid_positions' | 'mapping_mismatch';
const messages: Record<ModelErrorCode, string> = {
  invalid_glb: 'Model dosyası okunamadı.', external_resource: 'Model dış kaynak içeriyor.',
  no_mesh: 'Modelde üçgen yüzey bulunamadı.', invalid_positions: 'Modelde geçersiz konum bulundu.',
  mapping_mismatch: 'Model ve rig köşe eşlemesi uyuşmuyor.',
};
export class ModelError extends Error {
  readonly code: ModelErrorCode;
  constructor(code: ModelErrorCode, cause?: unknown) { super(messages[code], { cause }); this.name = 'ModelError'; this.code = code; }
}
export interface LoadedModel { root: Object3D; meshes: Mesh[]; vertexCount: number; bounds: ModelBounds; dispose(): void }

function validateJsonChunk(bytes: ArrayBuffer): void {
  const view = new DataView(bytes);
  if (bytes.byteLength < 20) throw new ModelError('invalid_glb');
  const length = view.getUint32(12, true);
  if (view.getUint32(16, true) !== 0x4e4f534a || length % 4 !== 0 || length > bytes.byteLength - 20) throw new ModelError('invalid_glb');
  let document: unknown;
  try { document = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(bytes, 20, length))); }
  catch (error) { throw new ModelError('invalid_glb', error); }
  if (!isRecord(document)) throw new ModelError('invalid_glb');
  for (const [key, description] of [['buffers', 'dış buffer'], ['images', 'dış görüntü']] as const) {
    if (!(key in document)) continue;
    const entries: unknown = document[key];
    if (!Array.isArray(entries)) throw new ModelError('invalid_glb');
    for (const entry of entries) {
      if (typeof entry !== 'object' || entry === null || Array.isArray(entry)) throw new ModelError('invalid_glb');
      if (!('uri' in entry)) continue;
      const uri: unknown = entry.uri;
      if (typeof uri !== 'string') throw new ModelError('invalid_glb');
      // naso_glb::read_glb ile aynı kural: data: dahil hiçbir URI kabul edilmez, veri GLB içinde gömülü olmalıdır.
      throw new ModelError('external_resource', new Error(description));
    }
  }
}

function disposeMeshes(meshes: Mesh[]): void {
  const geometries = new Set<BufferGeometry>();
  const materials = new Set<Material>();
  const textures = new Set<Texture>();
  for (const mesh of meshes) {
    geometries.add(mesh.geometry);
    for (const material of Array.isArray(mesh.material) ? mesh.material : [mesh.material]) materials.add(material);
  }
  for (const material of materials) for (const value of Object.values(material)) if (value instanceof Texture) textures.add(value);
  for (const texture of textures) texture.dispose();
  for (const material of materials) material.dispose();
  for (const geometry of geometries) geometry.dispose();
}

export async function loadModel(bytes: ArrayBuffer): Promise<LoadedModel> {
  if (bytes.byteLength < 12 || new DataView(bytes).getUint32(0, true) !== 0x46546c67 || new DataView(bytes).getUint32(4, true) !== 2 || new DataView(bytes).getUint32(8, true) !== bytes.byteLength) {
    throw new ModelError('invalid_glb', new Error('GLB başlığı geçersiz.'));
  }
  validateJsonChunk(bytes);
  const manager = new LoadingManager();
  let blocked = false;
  manager.setURLModifier((url) => {
    if (!/^blob:/i.test(url)) { blocked = true; throw new ModelError('external_resource', new Error('dış kaynak')); }
    return url;
  });
  let root: Object3D;
  try { root = (await new GLTFLoader(manager).parseAsync(bytes, '')).scene; }
  catch (error) { if (blocked) throw new ModelError('external_resource', new Error('dış kaynak')); if (error instanceof ModelError) throw error; throw new ModelError('invalid_glb', error); }
  const meshes: Mesh[] = [];
  root.traverse((object) => { if (object instanceof Mesh) meshes.push(object); });
  try {
    if (blocked) throw new ModelError('external_resource', new Error('dış kaynak'));
    root.updateMatrixWorld(true);
    if (!meshes.some((mesh) => {
      const position = mesh.geometry.getAttribute('position');
      return position && (mesh.geometry.index?.count ?? position.count) >= 3;
    })) throw new ModelError('no_mesh');
    const box = new Box3();
    const point = new Vector3();
    let vertexCount = 0;
    for (const mesh of meshes) {
      const position = mesh.geometry.getAttribute('position');
      if (!position) continue;
      vertexCount += position.count;
      for (let i = 0; i < position.count; i++) {
        point.fromBufferAttribute(position, i);
        if (![point.x, point.y, point.z].every(Number.isFinite)) throw new ModelError('invalid_positions');
        point.applyMatrix4(mesh.matrixWorld);
        if (![point.x, point.y, point.z].every(Number.isFinite)) throw new ModelError('invalid_positions');
        box.expandByPoint(point);
      }
      if (!mesh.geometry.getAttribute('normal')) mesh.geometry.computeVertexNormals();
    }
    const center = box.getCenter(new Vector3());
    let radius = 0;
    for (const mesh of meshes) {
      const position = mesh.geometry.getAttribute('position');
      if (!position) continue;
      for (let i = 0; i < position.count; i++) radius = Math.max(radius, point.fromBufferAttribute(position, i).applyMatrix4(mesh.matrixWorld).distanceTo(center));
    }
    const bounds: ModelBounds = { center: [center.x, center.y, center.z], radius };
    let disposed = false;
    return { root, meshes, vertexCount, bounds, dispose() {
      if (disposed) return;
      disposed = true;
      disposeMeshes(meshes);
    } };
  } catch (error) { disposeMeshes(meshes); throw error; }
}

export function checkRigMapping(vertexCount: number, result: Pick<GeometryResult, 'glb_to_rig_vertex' | 'rig_vertex_count'>): void {
  if (result.glb_to_rig_vertex.length !== vertexCount || !result.glb_to_rig_vertex.every((value) => Number.isInteger(value) && value >= 0 && value < result.rig_vertex_count)) throw new ModelError('mapping_mismatch');
}
