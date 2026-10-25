import { build } from 'vite';
import { fileURLToPath } from 'node:url';
import { copyFile } from 'node:fs/promises';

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
for (const name of ['install-ffmpeg.ps1', 'install-ffmpeg.sh']) {
  await copyFile(new URL(`../../scripts/${name}`, import.meta.url), new URL(`../dist/${name}`, import.meta.url));
}
