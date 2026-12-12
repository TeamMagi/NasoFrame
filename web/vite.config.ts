import react from '@vitejs/plugin-react';
import { loadEnv } from 'vite';
import { defineConfig } from 'vitest/config';

// Kurulu paketlerde @types/node yok; yalnızca kullanılan Node 20.19+ alanı tanımlanır.
declare global {
  interface ImportMeta {
    readonly dirname: string;
  }
}

const webRoot = import.meta.dirname.replaceAll('\\', '/');
const repositoryRoot = webRoot.slice(0, webRoot.lastIndexOf('/'));

export default defineConfig(({ command, mode }) => {
  // VITE_ değişkenleri pakete düz metin girer; belirteç dağıtılan dosyalara sızmamalı.
  if (command === 'build' && loadEnv(mode, webRoot, 'VITE_').VITE_API_TOKEN) {
    throw new Error('VITE_API_TOKEN yalnız geliştirme içindir; üretim derlemesinden önce kaldırın.');
  }
  return {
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
  };
});
