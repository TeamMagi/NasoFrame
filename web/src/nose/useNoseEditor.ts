import { useCallback, useEffect, useRef, useState } from 'react';
import type { ToolDef, ToolEdit } from '../contracts';
import { isRig } from '../contracts/rig';
import type { LoadedModel } from '../viewer/loadModel';
import { createDeltaNormals } from './deltaNormals';
import { modelGeometry } from './modelGeometry';
import { createNoseSession, NoseError } from './session';
import type { NoseErrorCode } from './session';

export type NoseEditorState =
  | { status: 'unavailable'; reason: 'no_model' | 'no_rig' | 'loading' | 'unsupported_model' | 'error'; error?: NoseErrorCode }
  | { status: 'ready'; tools: readonly ToolDef[] };

function errorCode(error: unknown): NoseErrorCode {
  return error instanceof NoseError ? error.code : new NoseError(error).code;
}

/** Yerel konumlar yalnız kendi mesh'lerinde karşılaştırılır; kare tamponları kurulumda ayrılır. */
function modelDeltaNormals(
  model: LoadedModel, geometry: ReturnType<typeof modelGeometry>, affected: Uint32Array, positions: Float32Array,
) {
  let vertexOffset = 0, faceOffset = 0, normalOffset = 0;
  const selected: number[] = [];
  const meshes = model.meshes.map((mesh) => {
    const count = mesh.geometry.getAttribute('position').count;
    const end = vertexOffset + count;
    const faceCount = mesh.geometry.getIndex()?.count ?? count;
    const triangles = new Uint32Array(faceCount);
    for (let i = 0; i < triangles.length; i++) triangles[i] = geometry.triangles[faceOffset + i]! - vertexOffset;
    const localAffected: number[] = [];
    for (const vertex of affected) {
      if (vertex >= vertexOffset && vertex < end) localAffected.push(vertex - vertexOffset);
    }
    const delta = createDeltaNormals(
      geometry.basePositions.subarray(vertexOffset * 3, end * 3),
      geometry.baseNormals.subarray(vertexOffset * 3, end * 3), triangles, Uint32Array.from(localAffected),
    );
    for (const vertex of delta.vertices) selected.push(vertexOffset + vertex);
    const entry = { delta, positions: positions.subarray(vertexOffset * 3, end * 3), normalOffset };
    vertexOffset = end;
    faceOffset += faceCount;
    normalOffset += delta.originalNormals.length;
    return entry;
  });
  const vertices = Uint32Array.from(selected);
  const originalNormals = new Float32Array(normalOffset);
  const normals = new Float32Array(normalOffset);
  for (const entry of meshes) originalNormals.set(entry.delta.originalNormals, entry.normalOffset);
  return { vertices, originalNormals, update() {
    for (let i = 0; i < meshes.length; i++) {
      const entry = meshes[i]!;
      normals.set(entry.delta.update(entry.positions), entry.normalOffset);
    }
    return normals;
  } };
}

export function useNoseEditor({ model, rig, glbToRig, rigVertexCount, onFrame }: {
  model: LoadedModel | null; rig: unknown | null; glbToRig: Uint32Array | null; rigVertexCount: number | null;
  onFrame: () => void;
}): { state: NoseEditorState; setEdits(edits: readonly ToolEdit[]): void; lastError: NoseErrorCode | null } {
  const [state, setState] = useState<NoseEditorState>({ status: 'unavailable', reason: 'no_model' });
  const [lastError, setLastError] = useState<NoseErrorCode | null>(null);
  const applyRef = useRef<((edits: readonly ToolEdit[]) => void) | null>(null);
  const onFrameRef = useRef(onFrame);
  useEffect(() => { onFrameRef.current = onFrame; }, [onFrame]);

  useEffect(() => {
    setLastError(null);
    if (!model) { setState({ status: 'unavailable', reason: 'no_model' }); return; }
    if (rig === null) { setState({ status: 'unavailable', reason: 'no_rig' }); return; }
    if (glbToRig === null || rigVertexCount === null) {
      setState({ status: 'unavailable', reason: 'error', error: 'invalid_mapping' });
      setLastError('invalid_mapping');
      return;
    }
    let geometry: ReturnType<typeof modelGeometry>;
    try { geometry = modelGeometry(model); }
    catch { setState({ status: 'unavailable', reason: 'unsupported_model' }); return; }
    let active = true;
    let release: (() => void) | undefined;
    setState({ status: 'unavailable', reason: 'loading' });
    void createNoseSession({ rig, glbPositions: geometry.basePositions, glbToRig, rigVertexCount }).then((session) => {
      if (!active) { session.dispose(); return; }
      if (!isRig(rig)) { session.dispose(); throw new NoseError('invalid_rig: Rig sözleşmesi geçersiz.'); }
      const positions = new Float32Array(geometry.basePositions);
      let delta: ReturnType<typeof modelDeltaNormals>;
      try { delta = modelDeltaNormals(model, geometry, session.affected, positions); }
      catch (error) { session.dispose(); throw error; }
      const originalPositions = new Float32Array(session.affected.length * 3);
      for (let slot = 0; slot < session.affected.length; slot++) {
        const source = session.affected[slot]! * 3, destination = slot * 3;
        originalPositions[destination] = positions[source]!;
        originalPositions[destination + 1] = positions[source + 1]!;
        originalPositions[destination + 2] = positions[source + 2]!;
      }
      let frame: number | null = null;
      let pending: readonly ToolEdit[] = [];
      let dirty = false;
      function restore() {
        if (!dirty) return;
        geometry.writePositions(session.affected, originalPositions);
        geometry.writeNormals(delta.vertices, delta.originalNormals);
        positions.set(geometry.basePositions);
        dirty = false;
        onFrameRef.current();
      }
      applyRef.current = (edits) => {
        pending = edits.map((edit) => ({ ...edit }));
        if (frame !== null) return;
        frame = requestAnimationFrame(() => {
          frame = null;
          if (!active) return;
          try {
            if (pending.every((edit) => edit.value === 0)) restore();
            else {
              const values = session.deform(pending);
              geometry.writePositions(session.affected, values);
              dirty = true;
              for (let slot = 0; slot < session.affected.length; slot++) {
                const source = slot * 3, destination = session.affected[slot]! * 3;
                positions[destination] = values[source]!;
                positions[destination + 1] = values[source + 1]!;
                positions[destination + 2] = values[source + 2]!;
              }
              geometry.writeNormals(delta.vertices, delta.update());
              onFrameRef.current();
            }
            setLastError(null);
          } catch (error) { setLastError(errorCode(error)); }
        });
      };
      release = () => {
        if (frame !== null) cancelAnimationFrame(frame);
        try { restore(); }
        finally { session.dispose(); }
      };
      setState({ status: 'ready', tools: rig.tools });
    }).catch((error: unknown) => {
      if (!active) return;
      const code = errorCode(error);
      setLastError(code);
      setState({ status: 'unavailable', reason: 'error', error: code });
    });
    return () => {
      active = false;
      applyRef.current = null;
      release?.();
    };
  }, [model, rig, glbToRig, rigVertexCount]);

  const setEdits = useCallback((edits: readonly ToolEdit[]) => { applyRef.current?.(edits); }, []);
  return { state, setEdits, lastError };
}
