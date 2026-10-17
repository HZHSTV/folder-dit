// Design-time tool only: npm install sharp in a temporary tools directory.
// Committed PNG/ICNS/ICO files are used directly by normal builds.
const fs = require('node:fs');
const path = require('node:path');
const sharp = require('sharp');

async function main() {
  const assets = path.resolve(__dirname, '../assets');
  const source = fs.readFileSync(path.join(assets, 'app-icon.svg'));
  const sizes = [16, 32, 48, 64, 128, 256, 512, 1024];
  const images = new Map();
  for (const size of sizes) {
    images.set(size, await sharp(source, { density: 192 }).resize(size, size).png().toBuffer());
  }
  fs.writeFileSync(path.join(assets, 'app-icon.png'), images.get(1024));
  const types = new Map([[16, 'icp4'], [32, 'icp5'], [64, 'icp6'], [128, 'ic07'], [256, 'ic08'], [512, 'ic09'], [1024, 'ic10']]);
  const chunks = [];
  for (const [size, type] of types) {
    const data = images.get(size);
    const header = Buffer.alloc(8);
    header.write(type);
    header.writeUInt32BE(data.length + 8, 4);
    chunks.push(header, data);
  }
  const icns = Buffer.alloc(8);
  icns.write('icns');
  icns.writeUInt32BE(8 + chunks.reduce((total, chunk) => total + chunk.length, 0), 4);
  fs.writeFileSync(path.join(assets, 'app-icon.icns'), Buffer.concat([icns, ...chunks]));
  const iconSizes = sizes.filter(size => size <= 256);
  const directory = Buffer.alloc(6 + 16 * iconSizes.length);
  directory.writeUInt16LE(1, 2);
  directory.writeUInt16LE(iconSizes.length, 4);
  let offset = directory.length;
  iconSizes.forEach((size, index) => {
    const entry = 6 + index * 16;
    const data = images.get(size);
    directory[entry] = directory[entry + 1] = size === 256 ? 0 : size;
    directory.writeUInt16LE(1, entry + 4);
    directory.writeUInt16LE(32, entry + 6);
    directory.writeUInt32LE(data.length, entry + 8);
    directory.writeUInt32LE(offset, entry + 12);
    offset += data.length;
  });
  fs.writeFileSync(path.join(assets, 'app-icon.ico'), Buffer.concat([directory, ...iconSizes.map(size => images.get(size))]));
}
main().catch(error => { console.error(error); process.exitCode = 1; });
