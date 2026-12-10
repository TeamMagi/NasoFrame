import react from '@vitejs/plugin-react';
import { defineConfig } from 'vitest/config';

// Kurulu paketlerde @types/node yok; yalnızca kullanılan Node 20.19+ alanı tanımlanır.
declare global {
  interface ImportMeta {
    readonly dirname: string;
  }
}

const webRoot = import.meta.dirname.replaceAll('\\', '/');
const repositoryRoot = webRoot.slice(0, webRoot.lastIndexOf('/'));

export default defineConfig({
  plugins: [react()],
  base: './',
  resolve: {
    alias: {
      '@contracts': `${repositoryRoot}/crates/contracts/bindings`,
      '@': `${webRoot}/src`,
    },
  },
  server: {
    fs: {
      allow: [webRoot, `${repositoryRoot}/crates/contracts/bindings`, `${repositoryRoot}/docs/contracts`],
    },
  },
  test: {
    include: ['src/**/*.test.{ts,tsx}', 'scripts/**/*.test.mjs'],
    environment: 'jsdom',
    setupFiles: ['./src/test/setup.ts'],
    globals: false,
  },
});
