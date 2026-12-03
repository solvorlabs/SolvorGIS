// Web-ready images for the website, made from the committed sources:
//   public/screens/*.png  -> public/screens/*.webp (what the pages show; about a tenth of the size)
//   public/favicon.svg    -> public/icons/{apple-touch-icon,icon-192,icon-512,icon-maskable-512}.png
//   og image (1200 x 630) -> public/og/solvor-gis.png (social previews: links shared in chats and search)
//
//   pnpm --filter @solvor/site run assets
import { mkdirSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import sharp from "sharp";

const PUB = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "public");
const TEAL = "#0e6e73";
const INK = "#0f171c";

// Screenshots: WebP at the same 1600 x 1000 size, so the page layout does not change.
for (const f of readdirSync(path.join(PUB, "screens")).filter((n) => n.endsWith(".png"))) {
  const src = path.join(PUB, "screens", f);
  const out = src.replace(/\.png$/, ".webp");
  const info = await sharp(src).webp({ quality: 82, effort: 6 }).toFile(out);
  console.log("webp", f, `${Math.round(info.size / 1024)} KB`);
}

// The feature video's poster (apps/video renders out/poster.png; copy it to public/video/tour-poster.png).
try {
  const src = path.join(PUB, "video", "tour-poster.png");
  const info = await sharp(src).resize(1280, 720).webp({ quality: 82 }).toFile(src.replace(/\.png$/, ".webp"));
  console.log("webp tour-poster", `${Math.round(info.size / 1024)} KB`);
} catch {
  // No poster yet.
}

// Icons from the favicon (the contour mark), on its own teal disc.
mkdirSync(path.join(PUB, "icons"), { recursive: true });
const svg = readFileSync(path.join(PUB, "favicon.svg"));
for (const [name, px] of [["apple-touch-icon", 180], ["icon-192", 192], ["icon-512", 512]]) {
  await sharp(svg, { density: 72 * (px / 32) * 1.2 }).resize(px, px).png().toFile(path.join(PUB, "icons", `${name}.png`));
  console.log("icon", name, px);
}
// Maskable: the mark inside the 80 % safe zone on a full-bleed teal square (Android crops it to a shape).
const mark = await sharp(svg, { density: 1200 }).resize(400, 400).png().toBuffer();
await sharp({ create: { width: 512, height: 512, channels: 4, background: TEAL } })
  .composite([{ input: mark, gravity: "center" }]).png().toFile(path.join(PUB, "icons", "icon-maskable-512.png"));
console.log("icon maskable 512");

// Social preview: brand, one line on what it is, and the real workspace screenshot.
mkdirSync(path.join(PUB, "og"), { recursive: true });
const W = 1200, H = 630;
const rings = Array.from({ length: 9 }, (_, i) =>
  `<ellipse cx="160" cy="560" rx="${120 + i * 70}" ry="${80 + i * 52}" fill="none" stroke="#9be3dd" stroke-opacity="${0.16 - i * 0.012}" stroke-width="1.5"/>`).join("");
const text = `<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="${H}">
  <rect width="${W}" height="${H}" fill="${INK}"/>${rings}
  <g transform="translate(64,70)"><circle cx="22" cy="22" r="21" fill="${TEAL}"/><g fill="none" stroke="#9be3dd" stroke-width="2.2"><circle cx="22" cy="22" r="15"/><circle cx="22" cy="22" r="9.5"/><circle cx="22" cy="22" r="4"/></g></g>
  <text x="122" y="104" font-family="Segoe UI, Ubuntu, Arial, sans-serif" font-size="34" font-weight="700" fill="#ffffff">Solvor GIS</text>
  <text x="64" y="210" font-family="Segoe UI, Ubuntu, Arial, sans-serif" font-size="54" font-weight="800" fill="#ffffff">A GIS that keeps</text>
  <text x="64" y="278" font-family="Segoe UI, Ubuntu, Arial, sans-serif" font-size="54" font-weight="800" fill="#ffffff">working offline.</text>
  <text x="64" y="346" font-family="Segoe UI, Ubuntu, Arial, sans-serif" font-size="25" fill="#c9d6dc">Maps, editing, analysis, imagery, terrain,</text>
  <text x="64" y="382" font-family="Segoe UI, Ubuntu, Arial, sans-serif" font-size="25" fill="#c9d6dc">routing and print. Free and open source.</text>
  <rect x="64" y="452" width="372" height="64" rx="10" fill="${TEAL}"/>
  <text x="250" y="494" text-anchor="middle" font-family="Segoe UI, Ubuntu, Arial, sans-serif" font-size="25" font-weight="700" fill="#ffffff">Windows · Linux · Web</text>
  <text x="64" y="574" font-family="Segoe UI, Ubuntu, Arial, sans-serif" font-size="22" fill="#9be3dd">gis.solvor.co.in</text>
</svg>`;
const shotW = 592, shotH = 370;
const shot = await sharp(path.join(PUB, "screens", "workspace.png")).resize(shotW, shotH).png().toBuffer();
const frame = await sharp({ create: { width: shotW + 12, height: shotH + 12, channels: 4, background: "#2a3a43" } })
  .composite([{ input: shot, left: 6, top: 6 }]).png().toBuffer();
await sharp(Buffer.from(text)).composite([{ input: frame, left: W - shotW - 12 - 40, top: Math.round((H - shotH - 12) / 2) + 20 }])
  .png({ compressionLevel: 9 }).toFile(path.join(PUB, "og", "solvor-gis.png"));
console.log("og image", W, H);
