// @vitest-environment node
import { expect, it } from 'vitest';
import { isRecord } from '../contracts/examples';
import { readGlb } from '../fixtures/synthetic/glb';
import { NoseSession as WasmNoseSession } from './pkg/naso_nose';
import { createNoseSession, loadNose } from './session';

type Edit = { tool: string; value: number };
type Golden = { schema_version: number; template_hash: string; affected: number[]; cases: { name: string; edits: Edit[]; displacements_nm: number[] }[] };
type Rig = { template_hash: string; landmarks: Record<string, unknown>; tools: { name: string; max: number }[] };

const fsName: string = 'node:fs';
const fs: unknown = await import(fsName);
if (!isRecord(fs) || typeof fs.readFileSync !== 'function') throw new Error('Node dosya sistemi bulunamadı.');
const readFile = fs.readFileSync as (path: URL) => Uint8Array;
const read = (path: string) => readFile(new URL(path, import.meta.url));
const parse = (path: string): unknown => JSON.parse(new TextDecoder().decode(read(path)));
const golden = parse('../../fixtures/nose-parity/golden.json') as Golden;
const rig = parse('../../fixtures/synthetic-head/head.rig.json') as Rig;
const positions = readGlb(read('../../fixtures/synthetic-head/head.glb')).positions;
const count = positions.length / 3;
const mapping = Uint32Array.from({ length: count }, (_, i) => i);

it('gerçek WASM native golden sonuçlarıyla eşleşir', async () => {
  await loadNose(new Uint8Array(read('./pkg/naso_nose_bg.wasm')));
  const session = await createNoseSession({ rig, glbPositions: positions, glbToRig: mapping, rigVertexCount: count });
  try {
    expect(golden.schema_version).toBe(1);
    expect(golden.template_hash).toBe(rig.template_hash);
    expect(Array.from(session.affected)).toEqual(golden.affected);
    let maximumMm = 0;
    for (const testCase of golden.cases) {
      const result = session.deform(testCase.edits);
      expect(result.length).toBe(golden.affected.length * 3);
      expect(testCase.displacements_nm.length).toBe(result.length);
      let displacementMm = 0;
      for (let slot = 0; slot < golden.affected.length; slot++) {
        let differenceSquared = 0, displacementSquared = 0;
        for (let axis = 0; axis < 3; axis++) {
          const offset = 3 * slot + axis;
          const delta = testCase.displacements_nm[offset]! * 1e-9;
          const difference = result[offset]! - (positions[3 * golden.affected[slot]! + axis]! + delta);
          differenceSquared += difference * difference;
          displacementSquared += delta * delta;
        }
        const differenceMm = Math.sqrt(differenceSquared) * 1000;
        expect(differenceMm, `${testCase.name}, köşe ${golden.affected[slot]}`).toBeLessThan(0.01);
        maximumMm = Math.max(maximumMm, differenceMm);
        displacementMm = Math.max(displacementMm, Math.sqrt(displacementSquared) * 1000);
      }
      if (testCase.edits.length) expect(displacementMm, testCase.name).toBeGreaterThan(0.1);
      else {
        const bits = new Uint32Array(result.buffer, result.byteOffset, result.length);
        const baseBits = new Uint32Array(positions.buffer, positions.byteOffset, positions.length);
        golden.affected.forEach((index, slot) => {
          for (let axis = 0; axis < 3; axis++) expect(bits[slot * 3 + axis]).toBe(baseBits[index * 3 + axis]);
        });
      }
    }
    console.info(`En büyük native–WASM farkı: ${maximumMm} mm`);
    expect(maximumMm).toBeLessThan(0.0001);
  } finally { session.dispose(); }
});

it('dikiş kopyaları aynı f32 bitlerini alır', async () => {
  await loadNose(new Uint8Array(read('./pkg/naso_nose_bg.wasm')));
  const copies = golden.affected.slice(0, 8);
  const expanded = new Float32Array(positions.length + copies.length * 3);
  expanded.set(positions);
  copies.forEach((index, i) => expanded.set(positions.subarray(index * 3, index * 3 + 3), positions.length + i * 3));
  const expandedMapping = new Uint32Array(count + copies.length);
  expandedMapping.set(mapping); expandedMapping.set(copies, count);
  const session = await createNoseSession({ rig, glbPositions: expanded, glbToRig: expandedMapping, rigVertexCount: count });
  try {
    for (const testCase of golden.cases) {
      const result = session.deform(testCase.edits);
      const bits = new Uint32Array(result.buffer, result.byteOffset, result.length);
      copies.forEach((index, i) => {
        const originalSlot = session.affected.indexOf(index), copySlot = session.affected.indexOf(count + i);
        expect(originalSlot).toBeGreaterThanOrEqual(0); expect(copySlot).toBeGreaterThanOrEqual(0);
        for (let axis = 0; axis < 3; axis++) expect(bits[copySlot * 3 + axis]).toBe(bits[originalSlot * 3 + axis]);
      });
    }
  } finally { session.dispose(); }
});

it('hata kodları gerçek WASM tarafından üretilir', async () => {
  await loadNose(new Uint8Array(read('./pkg/naso_nose_bg.wasm')));
  const session = new WasmNoseSession(JSON.stringify(rig), positions, mapping, count);
  try {
    const tool = rig.tools[0]!;
    const name = tool.name;
    const edit = { tool: name, value: 1 };
    expect(() => session.deform(JSON.stringify([{ tool: 'bilinmeyen', value: 1 }]))).toThrow(/^unknown_tool:/);
    expect(() => session.deform(JSON.stringify([edit, edit]))).toThrow(/^duplicate_tool:/);
    expect(() => session.deform(JSON.stringify([{ tool: name, value: tool.max + 1 }]))).toThrow(/^value_out_of_range:/);
    expect(() => session.deform(JSON.stringify([{ tool: name, value: NaN }]))).toThrow(/^value_out_of_range:/);
  } finally { session.free(); }
  const missing = golden.affected[0];
  const reducedMapping = Uint32Array.from(mapping.filter((index) => index !== missing));
  const reducedPositions = new Float32Array(reducedMapping.length * 3);
  reducedMapping.forEach((index, i) => reducedPositions.set(positions.subarray(index * 3, index * 3 + 3), i * 3));
  expect(() => new WasmNoseSession(JSON.stringify(rig), reducedPositions, reducedMapping, count)).toThrow(/^invalid_mapping:/);
  const brokenRig = { ...rig, landmarks: { ...rig.landmarks } };
  delete brokenRig.landmarks.alar_left;
  expect(() => new WasmNoseSession(JSON.stringify(brokenRig), positions, mapping, count)).toThrow(/^missing_landmark:/);
});
