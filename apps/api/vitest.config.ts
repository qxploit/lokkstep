// Vitest configuration for the gateway's unit tests.
// Nest relies on decorator metadata (emitDecoratorMetadata) for dependency
// injection; Vitest's default transformer does not emit it, so test files
// are compiled with SWC instead.
import swc from 'unplugin-swc'
import { defineConfig } from 'vitest/config'

export default defineConfig({
  test: {
    globals: true,
    root: './',
    include: ['src/**/*.spec.ts'],
  },
  plugins: [
    // Explicit ES module output so an unrelated .swcrc cannot change it.
    swc.vite({ module: { type: 'es6' } }),
  ],
})
