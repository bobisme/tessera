// Draws every icon from public/favicon.svg: favicon.ico, apple-touch-icon.png
// and the web app icons. Run it after changing the SVG and commit the results.
import { join, resolve } from "node:path";
import sharp from "sharp";

const dir = resolve(import.meta.dir, "../public");
// Phone icons sit on a light ground, so drop the browser-tab dark mode.
const svg = (await Bun.file(join(dir, "favicon.svg")).text()).replace(/<style>.*?<\/style>/s, "");
const logo = (size) => sharp(Buffer.from(svg), { density: Math.max(72, size * 3) }).resize(size, size).png().toBuffer();

/** The logo on limestone, taking up `share` of the square. */
async function tile(name, size, share) {
  await sharp({ create: { width: size, height: size, channels: 3, background: "#f3efe6" } })
    .composite([{ input: await logo(Math.round(size * share)) }])
    .png({ palette: true })
    .toFile(join(dir, name));
}
await tile("apple-touch-icon.png", 180, 0.64);
await tile("icon-192.png", 192, 0.7);
await tile("icon-512.png", 512, 0.7);
// Android may crop this one to a circle 80% as wide as the square.
await tile("icon-maskable-512.png", 512, 0.52);

// An .ico is a small directory followed by PNG files.
const images = await Promise.all([16, 32, 48].map(async (size) => ({ size, png: await logo(size) })));
const header = Buffer.alloc(6 + 16 * images.length);
header.writeUInt16LE(1, 2);
header.writeUInt16LE(images.length, 4);
let at = header.length;
for (const [i, { size, png }] of images.entries()) {
  const entry = 6 + 16 * i;
  header.writeUInt8(size, entry);
  header.writeUInt8(size, entry + 1);
  header.writeUInt16LE(1, entry + 4);
  header.writeUInt16LE(32, entry + 6);
  header.writeUInt32LE(png.length, entry + 8);
  header.writeUInt32LE(at, entry + 12);
  at += png.length;
}
await Bun.write(join(dir, "favicon.ico"), Buffer.concat([header, ...images.map(({ png }) => png)]));
