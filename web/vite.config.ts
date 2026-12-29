import { fileURLToPath } from 'node:url'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'

const server = process.env.VITE_SERVER_HOST || 'http://127.0.0.1:8090'

export default defineConfig({
  // The page may lie in a folder of a proxy
  base: './',
  plugins: [react()],
  resolve: { alias: { '~': fileURLToPath(new URL('./src', import.meta.url)) } },
  build: {
    outDir: 'build',
    assetsDir: 'static',
    license: { fileName: 'licenses.txt' },
    // Browsers of TVs are years old and never updated
    target: ['chrome69', 'safari13', 'firefox78'],
    cssTarget: ['chrome69', 'safari13', 'firefox78'],
  },
  server: {
    port: 3000,
    proxy: {
      '^/(torrents?|viewed|cache|settings|stream|play|playlist|playlistall|shutdown|echo|torznab|jacred|search|tmdb|gst|mediabase|waf|ssl|logs|subs|ffp|runtime|download|storage|stat|magnets|swagger)(/|\\?|$)':
        server,
    },
  },
  test: {
    environment: 'jsdom',
    globals: true,
    setupFiles: ['src/test/setup.ts'],
    include: ['src/**/*.test.{ts,tsx}'],
    restoreMocks: true,
    unstubGlobals: true,
  },
})
