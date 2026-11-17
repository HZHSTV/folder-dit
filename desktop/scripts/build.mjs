import { build } from 'esbuild';
import { fileURLToPath } from 'node:url';
import { copyFile, mkdir, readFile, rm, writeFile } from 'node:fs/promises';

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

const desktopRoot = new URL('../', import.meta.url);
await rm(new URL('dist/', desktopRoot), { recursive: true, force: true });
await build({
  absWorkingDir: fileURLToPath(desktopRoot),
  entryPoints: ['renderer/main.tsx', 'renderer/styles.css'],
  outdir: 'dist/assets',
  bundle: true,
  format: 'esm',
  minify: true,
  define: { 'process.env.NODE_ENV': '"production"' },
  target: ['chrome111', 'edge111', 'firefox114', 'safari16.4', 'ios16.4'],
});
await copyFile(new URL('index.html', desktopRoot), new URL('dist/index.html', desktopRoot));
for (const name of ['install-ffmpeg.ps1', 'install-ffmpeg.sh']) {
  await copyFile(new URL(`../../scripts/${name}`, import.meta.url), new URL(`../dist/${name}`, import.meta.url));
}
