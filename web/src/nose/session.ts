import type { ToolEdit } from '../contracts';
import { isRig } from '../contracts/rig';
import init, { NoseSession as WasmNoseSession } from './pkg/naso_nose';
import wasmUrl from './pkg/naso_nose_bg.wasm?url';

const errorCodes = [
  'invalid_rig', 'missing_landmark', 'unknown_tool', 'duplicate_tool',
  'value_out_of_range', 'invalid_geometry', 'invalid_mapping', 'internal',
] as const;
export type NoseErrorCode = typeof errorCodes[number];

/** WASM hata metnindeki sabit kodu ve Türkçe açıklamayı ayırır. */
export class NoseError extends Error {
  readonly code: NoseErrorCode;

  constructor(error: unknown) {
    const text = error instanceof Error ? error.message : typeof error === 'string' ? error : 'Burun işlemi başarısız.';
    const parts = /^([a-z_]+):\s*([\s\S]*)$/.exec(text);
    super(parts?.[2] ?? text, { cause: error });
    this.name = 'NoseError';
    this.code = errorCodes.find((code) => code === parts?.[1]) ?? 'internal';
  }
}

let initialization: Promise<void> | undefined;

/** WASM'ı bir kez yükler; Node/test ortamında dosya yerine baytlar verilebilir. */
export function loadNose(bytes?: BufferSource): Promise<void> {
  initialization ??= Promise.resolve()
    .then(() => init({ module_or_path: bytes ?? wasmUrl }))
    .then(() => undefined)
    .catch((error: unknown) => {
      initialization = undefined;
      throw new NoseError(error);
    });
  return initialization;
}

/** Etkilenen GLB köşelerini ve oturumun yaşam döngüsünü sunar. */
export interface NoseSession {
  readonly affected: Uint32Array;
  deform(edits: readonly ToolEdit[]): Float32Array;
  dispose(): void;
}

/** Rig'i doğrular ve WASM belleğinin sahibi olan bir burun oturumu açar. */
export async function createNoseSession({ rig, glbPositions, glbToRig, rigVertexCount }: {
  rig: unknown;
  glbPositions: Float32Array;
  glbToRig: Uint32Array;
  rigVertexCount: number;
}): Promise<NoseSession> {
  if (!isRig(rig)) throw new NoseError('invalid_rig: Rig sözleşmesi geçersiz.');
  if (!Number.isInteger(rigVertexCount) || rigVertexCount < 1 || rigVertexCount > 0xffff_ffff) {
    throw new NoseError('invalid_mapping: Rig köşe sayısı pozitif bir u32 olmalıdır.');
  }
  await loadNose();
  let wasm: WasmNoseSession | undefined;
  try {
    wasm = new WasmNoseSession(JSON.stringify(rig), glbPositions, glbToRig, rigVertexCount);
    const affected = wasm.affected();
    let disposed = false;
    const session = wasm;
    return {
      affected,
      deform(edits) {
        if (disposed) throw new NoseError('internal: Burun oturumu kapatıldı; deform uygulanamaz.');
        try { return session.deform(JSON.stringify(edits)); }
        catch (error) { throw new NoseError(error); }
      },
      dispose() {
        if (disposed) return;
        disposed = true;
        session.free();
      },
    };
  } catch (error) {
    wasm?.free();
    throw new NoseError(error);
  }
}
