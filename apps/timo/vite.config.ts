import react from '@vitejs/plugin-react';
import { defineConfig } from 'vitest/config';

// The dev server serves the window page to `tauri dev` (src-tauri/tauri.conf.json devUrl).
// Port 15174 sits next to the web app's 15173 so both can run at once.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    host: '127.0.0.1',
    port: 15174,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**', '**/target/**'] },
  },
  build: { outDir: 'dist', emptyOutDir: true, target: 'es2022', chunkSizeWarningLimit: 1024 },
  test: { environment: 'node' },
});
