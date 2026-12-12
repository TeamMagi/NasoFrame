/** Rust şablon özetiyle aynı little-endian FNV-1a 64 akışı. */
export function templateHash(positions: Float64Array, faces: Uint32Array): string {
  let hash = 0xcbf29ce484222325n;
  const bytes = new DataView(new ArrayBuffer(8));
  const eat = (length: number) => {
    for (let i = 0; i < length; i++) {
      hash = BigInt.asUintN(64, (hash ^ BigInt(bytes.getUint8(i))) * 0x100000001b3n);
    }
  };
  for (const coordinate of positions) {
    bytes.setFloat64(0, coordinate, true);
    eat(8);
  }
  for (const index of faces) {
    bytes.setUint32(0, index, true);
    eat(4);
  }
  return hash.toString(16).padStart(16, '0');
}
