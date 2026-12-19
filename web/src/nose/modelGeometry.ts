import { BufferAttribute } from 'three';
import type { LoadedModel } from '../viewer/loadModel';

export class UnsupportedModelError extends Error {
  constructor() { super('unsupported_model'); }
}

type FloatAttribute = BufferAttribute & { array: Float32Array };

function isAttribute(value: unknown): value is FloatAttribute {
  return value instanceof BufferAttribute && value.array instanceof Float32Array
    && !value.normalized && value.itemSize === 3 && value.array.length === value.count * 3;
}

function attribute(value: unknown): FloatAttribute {
  if (!isAttribute(value)) throw new UnsupportedModelError();
  return value;
}

/** Mesh sırasını ve her mesh'in yerel köşe sırasını koruyan tek geometri görünümü. */
export function modelGeometry(model: LoadedModel) {
  const segments = model.meshes.map((mesh) => ({
    position: attribute(mesh.geometry.getAttribute('position')),
    normal: attribute(mesh.geometry.getAttribute('normal')),
    index: mesh.geometry.getIndex(),
  }));
  const targets = [...new Set(segments.flatMap(({ position, normal }) => [position, normal]))];
  const targetSlots = new Map(targets.map((target, slot) => [target, slot]));
  const changed = new Uint8Array(targets.length);
  const basePositions = new Float32Array(model.vertexCount * 3);
  const baseNormals = new Float32Array(basePositions.length);
  const owners: { position: FloatAttribute; normal: FloatAttribute; local: number }[] = [];
  const triangles: number[] = [];
  let offset = 0;
  for (const { position, normal, index } of segments) {
    if (normal.count !== position.count || offset + position.count > model.vertexCount) throw new UnsupportedModelError();
    basePositions.set(position.array, offset * 3);
    baseNormals.set(normal.array, offset * 3);
    const count = index?.count ?? position.count;
    if (count % 3 !== 0) throw new UnsupportedModelError();
    for (let i = 0; i < count; i++) {
      const vertex = index ? index.getX(i) : i;
      if (!Number.isInteger(vertex) || vertex < 0 || vertex >= position.count) throw new UnsupportedModelError();
      triangles.push(offset + vertex);
    }
    for (let local = 0; local < position.count; local++) owners.push({ position, normal, local });
    offset += position.count;
  }
  if (offset !== model.vertexCount || offset === 0) throw new UnsupportedModelError();

  function write(kind: 'position' | 'normal', vertices: Uint32Array, values: Float32Array) {
    if (values.length !== vertices.length * 3) throw new UnsupportedModelError();
    changed.fill(0);
    for (let slot = 0; slot < vertices.length; slot++) {
      const owner = owners[vertices[slot]!];
      if (!owner) throw new UnsupportedModelError();
      const target = owner[kind];
      const source = slot * 3, destination = owner.local * 3;
      target.array[destination] = values[source]!;
      target.array[destination + 1] = values[source + 1]!;
      target.array[destination + 2] = values[source + 2]!;
      changed[targetSlots.get(target)!] = 1;
    }
    for (let slot = 0; slot < targets.length; slot++) {
      if (changed[slot]) targets[slot]!.needsUpdate = true;
    }
  }

  return { basePositions, baseNormals, triangles: Uint32Array.from(triangles),
    writePositions: (vertices: Uint32Array, values: Float32Array) => write('position', vertices, values),
    writeNormals: (vertices: Uint32Array, values: Float32Array) => write('normal', vertices, values),
  };
}
