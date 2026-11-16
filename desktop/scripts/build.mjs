import { build } from 'vite';
import { fileURLToPath } from 'node:url';
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';

// Static CSS also honors system appearance before React initializes. Rust and
// Ant Design consume this same palette, so their control colors cannot drift.
const colors = JSON.parse(await readFile(new URL('../shared/colors.json', import.meta.url), 'utf8'));
const declarations = (mode) => Object.entries(colors[mode])
  .map(([name, value]) => `  --${name}: ${value};`).join('\n');
await mkdir(new URL('../.generated/', import.meta.url), { recursive: true });
await writeFile(new URL('../.generated/colors.css', import.meta.url),
  `:root { color-scheme: light;\n${declarations('light')}\n}\n` +
  `@media (prefers-color-scheme: dark) { :root:not([data-theme]) { color-scheme: dark;\n${declarations('dark')}\n} }\n` +
  `:root[data-theme="dark"] { color-scheme: dark;\n${declarations('dark')}\n}\n`);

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
