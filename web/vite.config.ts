import { defineConfig } from 'vite';
import preact from '@preact/preset-vite';
import { fileURLToPath } from 'node:url';

// Backend the dev server proxies to. Defaults to a local Ribbon panel.
const target = process.env.RIBBON_API || 'http://127.0.0.1:8100';

const proxy = {
  target,
  changeOrigin: true,
  // Page loads (GET + text/html) are SPA routes, not API calls.
  bypass(req: any) {
    if (req.method === 'GET' && String(req.headers.accept || '').includes('text/html')) return '/index.html';
  },
  configure(p: any) {
    // Make session/XSRF checks on the backend see a same-origin request.
    p.on('proxyReq', (req: any) => {
      if (req.getHeader('origin')) req.setHeader('origin', target);
      const ref = req.getHeader('referer');
      if (typeof ref === 'string') req.setHeader('referer', ref.replace(/^https?:\/\/[^/]+/, target));
    });
  },
};

export default defineConfig({
  plugins: [preact()],
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
  server: {
    port: 5173,
    proxy: { '/api': proxy, '/auth/login': proxy, '/auth/logout': proxy, '/auth/password': proxy, '/sanctum': proxy, '/install.sh': proxy, '/extensions/icon': proxy },
  },
  build: {
    target: 'es2022',
    cssCodeSplit: true,
    sourcemap: false,
    chunkSizeWarningLimit: 900,
  },
});
