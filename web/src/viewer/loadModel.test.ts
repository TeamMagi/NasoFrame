// @vitest-environment node
import { buildSyntheticFixture } from '../fixtures/synthetic';
import { BufferGeometry, Material } from 'three';
import { describe, expect, it, vi } from 'vitest';
import { readGlb } from '../fixtures/synthetic/glb';
import { checkRigMapping, loadModel, ModelError } from './loadModel';

const fixture = buildSyntheticFixture().glb;
const bytes = () => Uint8Array.from(fixture).buffer;
function jsonGlb(document: object): ArrayBuffer {
  const json = new TextEncoder().encode(JSON.stringify(document));
  const length = Math.ceil(json.length / 4) * 4;
  const result = new Uint8Array(20 + length), view = new DataView(result.buffer);
  view.setUint32(0, 0x46546c67, true); view.setUint32(4, 2, true); view.setUint32(8, result.length, true);
  view.setUint32(12, length, true); view.setUint32(16, 0x4e4f534a, true);
  result.fill(32, 20); result.set(json, 20); return result.buffer;
}
const code = (value: unknown) => value instanceof ModelError ? value.code : undefined;

describe('model yükleyici', () => {
  it('fikstürün köşe ve indeks baytlarını sıralarıyla korur ve kaynakları bir kez bırakır', async () => {
    const expected = readGlb(fixture), model = await loadModel(bytes());
    const geometry = model.meshes[0]!.geometry, position = geometry.getAttribute('position'), index = geometry.getIndex();
    expect(new Uint8Array(position.array.buffer, position.array.byteOffset, position.array.byteLength)).toEqual(new Uint8Array(expected.positions.buffer));
    expect(index).not.toBeNull();
    if (!index) throw new Error('İndeks eksik.');
    expect(new Uint8Array(index.array.buffer, index.array.byteOffset, index.array.byteLength)).toEqual(new Uint8Array(expected.faces.buffer));
    expect(model.vertexCount).toBe(expected.positions.length / 3);
    const dispose = vi.spyOn(geometry, 'dispose'); model.dispose(); model.dispose(); expect(dispose).toHaveBeenCalledTimes(1);
  });
  it('bozuk dosyayı ve yüzeysiz modeli reddeder', async () => {
    await expect(loadModel(new Uint8Array([1, 2, 3]).buffer).catch(code)).resolves.toBe('invalid_glb');
    await expect(loadModel(jsonGlb({ asset: { version: '2.0' }, scene: 0, scenes: [{ nodes: [] }] })).catch(code)).resolves.toBe('no_mesh');
  });
  it('dış kaynağı ağ isteğinden önce reddeder', async () => {
    const document = { asset: { version: '2.0' }, scene: 0, scenes: [{ nodes: [0] }], nodes: [{ mesh: 0 }], meshes: [{ primitives: [{ attributes: { POSITION: 0 } }] }], buffers: [{ uri: 'https://example.org/a.bin', byteLength: 36 }], bufferViews: [{ buffer: 0, byteLength: 36 }], accessors: [{ bufferView: 0, componentType: 5126, count: 3, type: 'VEC3', min: [0, 0, 0], max: [1, 1, 1] }] };
    await expect(loadModel(jsonGlb(document)).catch(code)).resolves.toBe('external_resource');
  });
  it('bağlı dış görüntüleri ve göreli URI adreslerini reddeder', async () => {
    for (const uri of ['https://example.org/private.png?secret=abc', 'a.png']) {
      const document = { asset: { version: '2.0' }, scene: 0, scenes: [{ nodes: [0] }], nodes: [{ mesh: 0 }],
        meshes: [{ primitives: [{ attributes: { POSITION: 0 }, material: 0 }] }],
        materials: [{ pbrMetallicRoughness: { baseColorTexture: { index: 0 } } }], textures: [{ source: 0 }], images: [{ uri }],
        buffers: [{ byteLength: 36 }],
        bufferViews: [{ buffer: 0, byteLength: 36 }], accessors: [{ bufferView: 0, componentType: 5126, count: 3, type: 'VEC3' }] };
      const error: unknown = await loadModel(jsonGlb(document)).catch((value: unknown) => value);
      expect(code(error)).toBe('external_resource');
      expect(String(error instanceof Error ? error.cause : '')).not.toContain(uri);
    }
  });
  it('data: URI, bozuk JSON ve parça başlığını reddeder', async () => {
    const document = { asset: { version: '2.0' }, scene: 0, scenes: [{ nodes: [0] }], nodes: [{ mesh: 0 }],
      meshes: [{ primitives: [{ attributes: { POSITION: 0 } }] }],
      buffers: [{ uri: 'data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAA', byteLength: 36 }],
      bufferViews: [{ buffer: 0, byteLength: 36 }], accessors: [{ bufferView: 0, componentType: 5126, count: 3, type: 'VEC3' }] };
    await expect(loadModel(jsonGlb(document)).catch(code)).resolves.toBe('external_resource');
    const malformed = jsonGlb(document); new Uint8Array(malformed)[20] = 33;
    await expect(loadModel(malformed).catch(code)).resolves.toBe('invalid_glb');
    const wrongType = jsonGlb(document); new DataView(wrongType).setUint32(16, 0, true);
    await expect(loadModel(wrongType).catch(code)).resolves.toBe('invalid_glb');
    const wrongLength = jsonGlb(document); new DataView(wrongLength).setUint32(12, wrongLength.byteLength, true);
    await expect(loadModel(wrongLength).catch(code)).resolves.toBe('invalid_glb');
  });
  it('sonlu olmayan konumu reddeder', async () => {
    const geometryDispose = vi.spyOn(BufferGeometry.prototype, 'dispose');
    const materialDispose = vi.spyOn(Material.prototype, 'dispose');
    const modified = bytes(), view = new DataView(modified);
    const binaryStart = 28 + view.getUint32(12, true);
    view.setFloat32(binaryStart, NaN, true);
    await expect(loadModel(modified).catch(code)).resolves.toBe('invalid_positions');
    expect(geometryDispose).toHaveBeenCalled();
    expect(materialDispose).toHaveBeenCalled();
    geometryDispose.mockRestore(); materialDispose.mockRestore();
  });
  it('rig eşlemesini doğrular', () => {
    expect(() => checkRigMapping(2, { glb_to_rig_vertex: [1, 0], rig_vertex_count: 2 })).not.toThrow();
    for (const values of [[0], [0, 2], [-1, 0], [0, 0.5]]) expect(() => checkRigMapping(2, { glb_to_rig_vertex: values, rig_vertex_count: 2 })).toThrow(ModelError);
  });
});
