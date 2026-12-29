// Makes every picture of the icon from the drawings in brand/. Run it after a change: node packaging/icon.mjs
// It needs what the documentation is built with: (cd docs && npm install)
import { createRequire } from 'module';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'fs';
import { dirname, join } from 'path';
import { fileURLToPath } from 'url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const sharp = createRequire(join(root, 'docs/package.json'))('sharp');
const at = (file, n) => sharp(readFileSync(join(root, 'brand', file)), { density: 300 }).resize(n, n, { kernel: 'lanczos3' });
// Small ones have less detail.
const icon = (n) => at(n <= 32 ? 'icon-small.svg' : 'icon.svg', n);

writeFileSync(join(root, 'packaging/icon.png'), await icon(512).png().toBuffer());
writeFileSync(join(root, 'packaging/icon-mac.png'), await at('icon-mac.svg', 1024).png().toBuffer());
// The viewer draws these in its window, as RGBA.
writeFileSync(join(root, 'crates/viewer/src/icon.rgba'), await icon(64).ensureAlpha().raw().toBuffer());
writeFileSync(join(root, 'crates/viewer/src/icon-small.rgba'), await icon(32).ensureAlpha().raw().toBuffer());
copyFileSync(join(root, 'brand/icon-small.svg'), join(root, 'docs/public/favicon.svg'));

const sizes = [16, 20, 24, 30, 32, 36, 40, 48, 64, 256];
const pngs = await Promise.all(sizes.map((n) => icon(n).png().toBuffer()));
const head = Buffer.alloc(6 + 16 * sizes.length);
head.writeUInt16LE(1, 2);
head.writeUInt16LE(sizes.length, 4);
let offset = head.length;
sizes.forEach((n, i) => {
  const e = 6 + 16 * i;
  head[e] = head[e + 1] = n % 256;
  head.writeUInt16LE(1, e + 4);
  head.writeUInt16LE(32, e + 6);
  head.writeUInt32LE(pngs[i].length, e + 8);
  head.writeUInt32LE(offset, e + 12);
  offset += pngs[i].length;
});
writeFileSync(join(root, 'packaging/icon.ico'), Buffer.concat([head, ...pngs]));

// For phones, which cut out their own shape: the icon in the middle, with room around it.
const inside = async (n, part, background) => {
  const m = Math.round(n * part);
  const side = Math.round((n - m) / 2);
  const around = { top: side, bottom: n - m - side, left: side, right: n - m - side, background };
  return sharp(await at('icon.svg', m).png().toBuffer()).extend(around).flatten(background.alpha ? { background } : false).png().toBuffer();
};
writeFileSync(join(root, 'apps/android/app/src/main/res/drawable-nodpi/ic_launcher_foreground.png'), await inside(432, 0.5, { r: 0, g: 0, b: 0, alpha: 0 }));
mkdirSync(join(root, 'apps/ios/Slipstream/Assets.xcassets/AppIcon.appiconset'), { recursive: true });
writeFileSync(join(root, 'apps/ios/Slipstream/Assets.xcassets/AppIcon.appiconset/icon.png'), await inside(1024, 0.66, { r: 255, g: 255, b: 255, alpha: 1 }));
