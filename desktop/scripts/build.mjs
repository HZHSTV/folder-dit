import { build } from 'vite';
import { fileURLToPath } from 'node:url';

await build({
  root: fileURLToPath(new URL('../', import.meta.url)),
  base: './',
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    // This is an offline bundle. Ant Design's React Server Component markers
    // have no meaning in this client-only app.
    rolldownOptions: { checks: { moduleLevelDirective: false } },
  },
});
