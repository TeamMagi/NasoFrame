// @vitest-environment node
import { describe, expect, it } from 'vitest';

const forbidden = /mergeVertices|toNonIndexed|BufferGeometryUtils/;
const sources = import.meta.glob<string>('../**/*.{ts,tsx}', { query: '?raw', import: 'default', eager: true });
function violations(): string[] {
  return Object.entries(sources).filter(([path, source]) => !/\.(test|spec)\.tsx?$/.test(path) && forbidden.test(source)).map(([path]) => path);
}
describe('köşe sırası koruması', () => {
  it('yasak işlemleri örnek metinde yakalar', () => {
    for (const name of ['mergeVertices', 'toNonIndexed', 'BufferGeometryUtils']) expect(forbidden.test(`örnek ${name}`)).toBe(true);
    expect(forbidden.test('geometry.computeVertexNormals()')).toBe(false);
  });
  it('kaynak dosyalarında yasak işlem bulunmaz', () => { expect(Object.keys(sources)).toContain('./engine.ts'); expect(Object.keys(sources)).toContain('./loadModel.ts'); expect(Object.keys(sources)).toContain('../api/http.ts'); expect(violations()).toEqual([]); });
});
