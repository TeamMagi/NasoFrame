// @vitest-environment node
import { expect, it } from 'vitest';
import { Mesh } from 'three';
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js';
import { generateHead } from './head';
import { readGlb, writeGlb } from './glb';
import { templateHash } from './hash';

const head = generateHead();

it('GLB konum, normal, yüz sırası ve hash değerini aynen korur', () => {
  const hash = templateHash(head.positions, head.faces);
  const bytes = writeGlb(head, { template_hash: hash });
  const result = readGlb(bytes);
  expect(result.positions).toEqual(Float32Array.from(head.positions));
  expect(result.normals).toEqual(head.normals);
  expect(result.faces).toEqual(head.faces);
  expect(result.extras).toEqual({ template_hash: hash });
  expect(templateHash(Float64Array.from(result.positions), result.faces)).toBe(hash);
  expect(writeGlb(head, { template_hash: hash })).toEqual(bytes);
  expect(bytes.length).toBeLessThan(512 * 1024);
  const padded = new Uint8Array(bytes.length + 7);
  padded.set(bytes, 3);
  expect(readGlb(padded.subarray(3, 3 + bytes.length)).positions).toEqual(result.positions);
});

it('hatalı başlık ve parça uzunluklarını Türkçe hatayla reddeder', () => {
  const bytes = writeGlb(head);
  expect(() => readGlb(bytes.subarray(0, 10))).toThrow('başlık eksik');
  expect(() => readGlb(bytes.subarray(0, bytes.length - 4))).toThrow('dosya uzunluğu');
  const corrupt = (offset: number, value: number) => {
    const copy = bytes.slice();
    new DataView(copy.buffer).setUint32(offset, value, true);
    return copy;
  };
  expect(() => readGlb(corrupt(0, 0))).toThrow('imza veya sürüm');
  expect(() => readGlb(corrupt(4, 1))).toThrow('imza veya sürüm');
  expect(() => readGlb(corrupt(12, bytes.length))).toThrow('parça uzunluğu');
  expect(() => readGlb(corrupt(12, 1))).toThrow('parça uzunluğu veya hizası');
  expect(() => readGlb(corrupt(16, 0x004e4942))).toThrow('ilk parça JSON');
  expect(() => readGlb(corrupt(20, 0))).toThrow('JSON parçası çözümlenemedi');
});

it('Three GLTFLoader konum sayısını ve ilk/son köşeleri doğrular', async () => {
  const bytes = writeGlb(head);
  const buffer = new ArrayBuffer(bytes.length);
  new Uint8Array(buffer).set(bytes);
  const loaded = await new GLTFLoader().parseAsync(buffer, '');
  let found = false;
  loaded.scene.traverse((object) => {
    if (!(object instanceof Mesh)) return;
    found = true;
    const positions = object.geometry.getAttribute('position');
    expect(positions.count).toBe(head.positions.length / 3);
    for (const index of [0, positions.count - 1]) {
      expect([positions.getX(index), positions.getY(index), positions.getZ(index)])
        .toEqual(Array.from(head.positions.slice(3 * index, 3 * index + 3)));
    }
  });
  expect(found).toBe(true);
});
