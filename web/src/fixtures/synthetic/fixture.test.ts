// @vitest-environment node
import { expect, it } from 'vitest';
import { isRecord } from '../../contracts/examples';
import { buildSyntheticFixture } from './index';

// @types/node eklemeden yalnız kullanılan Node yüzeyini çalışma anında doğrularız.
const fsName: string = 'node:fs';
const processName: string = 'node:process';
const fs: unknown = await import(fsName);
const runtime: unknown = await import(processName);
function isFileSystem(value: unknown): value is {
  readFileSync(path: URL): Uint8Array;
  writeFileSync(path: URL, contents: string | Uint8Array): void;
  mkdirSync(path: URL, options: { recursive: boolean }): void;
} {
  return isRecord(value) && ['readFileSync', 'writeFileSync', 'mkdirSync'].every((name) => typeof value[name] === 'function');
}

it('üretilen GLB ve rig diskteki altın fikstürle bayt bayt aynıdır', () => {
  if (!isFileSystem(fs) || !isRecord(runtime) || !isRecord(runtime.env)) throw new Error('Node dosya sistemi veya ortamı bulunamadı.');
  const result = buildSyntheticFixture();
  const directory = new URL('../../../fixtures/synthetic-head/', import.meta.url);
  const glbPath = new URL('head.glb', directory), rigPath = new URL('head.rig.json', directory);
  if (runtime.env.NASO_UPDATE_FIXTURES === '1') {
    fs.mkdirSync(directory, { recursive: true });
    fs.writeFileSync(glbPath, result.glb);
    fs.writeFileSync(rigPath, result.rigJson);
    fs.writeFileSync(new URL('README.md', directory),
      `# Sentetik kafa fikstürü\n\nTamamen parametrik elipsoid, C1 burun profili ve altı araçlı rig. Gerçek yüz, hasta veya FLAME verisi içermez.\n\n`
      + `Enlem/boylam ızgarası önde ve ekvatorda sıklaştırılır; kutuplar tektir, dikiş köşesi tekrarlanmaz. Landmark'lar en yakın üçgen yüzeyine projekte edilir; araç ağırlıkları burun bölgesi ve iki halka içinde kenar uzunluklu Dijkstra ile üretilir.\n\n`
      + `- Köşe: ${result.vertexCount}\n- Üçgen yüz: ${2 * result.vertexCount - 4}\n- template_hash: ${result.rig.template_hash}\n`
      + `- Geometri: metre; +Y yukarı, +Z ileri, +X kişinin solu. Araç değerleri mm/derece.\n\n`
      + `Web dizininde yeniden üretim: \`npm run fixtures:update\`. Köşe sırası korunur; GLB float32 koordinatları f64 şablonla aynı değerlerdir.\n`);
  }
  expect(result.glb.length).toBeLessThan(512 * 1024);
  expect(new Uint8Array(fs.readFileSync(glbPath))).toEqual(result.glb);
  expect(new Uint8Array(fs.readFileSync(rigPath))).toEqual(new TextEncoder().encode(result.rigJson));
});
