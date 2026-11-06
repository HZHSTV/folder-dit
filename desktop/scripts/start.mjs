import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const child = spawn(process.platform === 'win32' ? 'target/debug/folder.exe' : 'target/debug/folder', process.argv.slice(2), {
  cwd: root,
  stdio: 'inherit',
});
child.on('error', (error) => {
  console.error(`无法启动 Folder DIT，请先运行 npm run build。\n${error.message}`);
  process.exitCode = 1;
});
child.on('exit', (code) => { process.exitCode = code ?? 1; });
for (const signal of ['SIGINT', 'SIGTERM']) {
  process.on(signal, () => child.kill(signal));
}
