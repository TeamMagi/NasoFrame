import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const webRoot = fileURLToPath(new URL('../', import.meta.url));
const vitest = fileURLToPath(new URL('../node_modules/vitest/vitest.mjs', import.meta.url));
const child = spawn(process.execPath, [vitest, 'run', 'src/fixtures'], {
  cwd: webRoot, env: { ...process.env, NASO_UPDATE_FIXTURES: '1' }, stdio: 'inherit',
});
child.on('error', (error) => {
  console.error('Fikstür güncellemesi başlatılamadı:', error.message);
  process.exitCode = 1;
});
child.on('exit', (code) => { process.exitCode = code ?? 1; });
