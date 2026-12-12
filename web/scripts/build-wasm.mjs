import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const output = join(root, 'web', 'src', 'nose', 'pkg');

function run(command, args, capture = false) {
  const result = spawnSync(command, args, {
    cwd: root,
    encoding: 'utf8',
    stdio: capture ? 'pipe' : 'inherit',
    windowsHide: true,
  });
  if (result.error || result.status !== 0) {
    throw new Error(`${command} çalıştırılamadı: ${result.error?.message ?? result.stderr?.trim() ?? `çıkış kodu ${result.status}`}`);
  }
  return result.stdout?.trim();
}

function build() {
  if (process.argv.includes('--if-missing')
      && ['naso_nose.js', 'naso_nose.d.ts', 'naso_nose_bg.wasm'].every((file) => existsSync(join(output, file)))) return;

  const lock = readFileSync(join(root, 'Cargo.lock'), 'utf8');
  const packages = lock.split(/^\[\[package\]\]\s*$/m);
  const entry = packages.find((block) => /^name = "wasm-bindgen"\s*$/m.test(block));
  const version = entry?.match(/^version = "([^"]+)"\s*$/m)?.[1];
  if (!version) throw new Error("Cargo.lock içinde wasm-bindgen sürümü bulunamadı.");
  const install = `cargo install --locked wasm-bindgen-cli --version ${version}`;
  let installed;
  try {
    installed = run('wasm-bindgen', ['--version'], true);
  } catch {
    throw new Error(`wasm-bindgen-cli bulunamadı veya çalıştırılamadı. Kurulum: ${install}`);
  }
  if (installed !== `wasm-bindgen ${version}`) {
    throw new Error(`wasm-bindgen-cli sürümü Cargo.lock ile uyuşmuyor (${installed}; gereken ${version}). Kurulum: ${install} --force`);
  }

  run('cargo', ['build', '--locked', '--release', '-p', 'naso-nose', '--lib', '--target', 'wasm32-unknown-unknown']);
  const metadata = JSON.parse(run('cargo', ['metadata', '--no-deps', '--format-version', '1'], true));
  if (typeof metadata.target_directory !== 'string') throw new Error('Cargo hedef dizinini bildirmedi.');
  const wasm = join(metadata.target_directory, 'wasm32-unknown-unknown', 'release', 'naso_nose.wasm');
  run('wasm-bindgen', ['--target', 'web', '--out-dir', output, '--out-name', 'naso_nose', wasm]);
  console.log(`Burun WASM paketi hazır: ${output}`);
}

try {
  build();
} catch (error) {
  console.error(`WASM derlemesi başarısız: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
}
