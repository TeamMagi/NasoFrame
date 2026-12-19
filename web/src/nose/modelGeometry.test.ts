// @vitest-environment node
import { BufferAttribute, BufferGeometry, InterleavedBuffer, InterleavedBufferAttribute, Mesh, Object3D } from 'three';
import { describe, expect, it, vi } from 'vitest';
import type { LoadedModel } from '../viewer/loadModel';
import { createDeltaNormals } from './deltaNormals';
import { modelGeometry } from './modelGeometry';

function geometry(indexed: boolean) {
  const result = new BufferGeometry();
  result.setAttribute('position', new BufferAttribute(new Float32Array([0, -0, 0, 1, 0, 0, 0, 1, 0]), 3));
  result.setAttribute('normal', new BufferAttribute(new Float32Array([0, 0, 1, 0, 0, 1, 0, 0, 1]), 3));
  if (indexed) result.setIndex([2, 0, 1]);
  return result;
}
function model(geometries: BufferGeometry[]): LoadedModel {
  return { root: new Object3D(), meshes: geometries.map((item) => new Mesh(item)),
    vertexCount: geometries.reduce((total, item) => total + item.getAttribute('position').count, 0),
    bounds: { center: [0, 0, 0], radius: 1 }, dispose: vi.fn() };
}

describe('model geometri görünümü', () => {
  it('indekssiz mesh hareketinde komşu üçgenlerdeki dikiş köşelerinin normallerini de günceller', () => {
    const source = new BufferGeometry();
    source.setAttribute('position', new BufferAttribute(new Float32Array([
      0, 0, 0, 1, 0, 0, 0, 1, 0,
      1, 0, 0, 1, 1, 0, 0, 1, 0,
      1, 0, 0, 2, 0, 0, 1, 1, 0,
    ]), 3));
    source.setAttribute('normal', new BufferAttribute(new Float32Array([
      0, 0, 1, 0, 0, 1, 0, 0, 1,
      0, 0, 1, 0, 0, 1, 0, 0, 1,
      0, 0, 1, 0, 0, 1, 0, 0, 1,
    ]), 3));
    expect(source.getIndex()).toBeNull();
    const view = modelGeometry(model([source]));
    const delta = createDeltaNormals(view.basePositions, view.baseNormals, view.triangles, new Uint32Array([0]));
    expect(delta.vertices).toEqual(new Uint32Array([0, 1, 2, 3, 5, 6]));
    const moved = new Float32Array(view.basePositions); moved[2] = 1;
    view.writePositions(new Uint32Array([0]), new Float32Array([0, 0, 1]));
    view.writeNormals(delta.vertices, delta.update(moved));
    const result = source.getAttribute('normal').array;
    for (const vertex of [1, 3, 6]) {
      expect(result[vertex * 3]).toBe(Math.fround(1 / Math.sqrt(11)));
      expect(result[vertex * 3 + 1]).toBe(Math.fround(1 / Math.sqrt(11)));
      expect(result[vertex * 3 + 2]).toBe(Math.fround(3 / Math.sqrt(11)));
    }
    for (const vertex of [2, 5]) expect(result[vertex * 3]).toBe(Math.fround(1 / Math.sqrt(6)));
    for (const vertex of [4, 7, 8]) {
      expect(result.slice(vertex * 3, vertex * 3 + 3)).toEqual(view.baseNormals.slice(vertex * 3, vertex * 3 + 3));
    }
    view.writeNormals(delta.vertices, delta.update(view.basePositions));
    expect(new Uint32Array(result.buffer, result.byteOffset, result.length))
      .toEqual(new Uint32Array(view.baseNormals.buffer));
  });

  it('mesh ve köşe sırasını korur; indeksleri yalnız mesh ofsetiyle taşır', () => {
    const first = geometry(true), second = geometry(false);
    const view = modelGeometry(model([first, second]));
    expect(view.triangles).toEqual(new Uint32Array([2, 0, 1, 3, 4, 5]));
    const original = new Float32Array(view.basePositions);
    view.writePositions(new Uint32Array([4]), new Float32Array([7, 8, 9]));
    view.writeNormals(new Uint32Array([0]), new Float32Array([1, 0, 0]));
    expect(first.getAttribute('position')).toHaveProperty('version', 0);
    expect(second.getAttribute('position')).toHaveProperty('version', 1);
    expect(first.getAttribute('normal')).toHaveProperty('version', 1);
    expect(second.getAttribute('normal')).toHaveProperty('version', 0);
    expect(first.getAttribute('position').array).toEqual(original.subarray(0, 9));
    expect(second.getAttribute('position').array).toEqual(new Float32Array([0, -0, 0, 7, 8, 9, 0, 1, 0]));
    expect(view.basePositions).toEqual(original);
    expect(view.baseNormals[0]).toBe(0);
  });

  it.each(['position', 'normal'])('%s için interleaved, normalized ve farklı tipleri reddeder', (name) => {
    const invalid = [
      new InterleavedBufferAttribute(new InterleavedBuffer(new Float32Array(9), 3), 3, 0),
      new BufferAttribute(new Float32Array(9), 3, true),
      new BufferAttribute(new Uint16Array(9), 3),
      new BufferAttribute(new Float32Array(6), 2),
    ];
    for (const value of invalid) {
      const source = geometry(true); source.setAttribute(name, value);
      expect(() => modelGeometry(model([source]))).toThrow('unsupported_model');
    }
  });
});
