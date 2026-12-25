import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { configDefaults } from 'vitest/config';
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  test: {
    // One folder per run under target/, removed when the run passes (scripts/vitest-run-root.ts).
    globalSetup: ['scripts/vitest-run-root.ts'],
    exclude: [
      ...configDefaults.exclude,
      'target/**',
      'dist/**',
      'artifacts/**',
      'private/**',
      'scripts/%SystemDrive%/**',
      'src-tauri/target/**',
      'src-tauri/gen/**',
      'src-tauri/resources/**'
    ]
  },
  server: {
    host: '127.0.0.1',
    port: 1420,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**', '**/test-corpus/**'] }
  }
});
