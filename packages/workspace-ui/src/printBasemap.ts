/**
 * Print the basemap that is on screen. When the map shows an online, offline-area or custom
 * basemap, the app renders it for the layout's map frame (the same bounds the print scene
 * computes) in a hidden map at the print resolution and sends the image with the preview or
 * export; the scene draws it under the project layers. The installed basemap is drawn by the
 * scene itself, so nothing is sent for it.
 */
import type { PrintLayout } from "@solvor/contracts";
import { Map as MlMap } from "maplibre-gl";
import { glyphsTemplate } from "./glyphs";
import { ensureMapLibre } from "./maplibre";
import type { Workspace } from "./store";

export interface PrintBasemap {
  png: string;
  bounds: [number, number, number, number];
  attribution?: string;
  name?: string;
}

const R = 6378137;
const merc = (lon: number, lat: number): [number, number] => [(R * lon * Math.PI) / 180, R * Math.log(Math.tan(Math.PI / 4 + (lat * Math.PI) / 360))];
const unmerc = (x: number, y: number): [number, number] => [((x / R) * 180) / Math.PI, ((2 * Math.atan(Math.exp(y / R)) - Math.PI / 2) * 180) / Math.PI];

/** Web Mercator bounds of a layout's map frame (as in the print scene, rotation included). */
export function frameBounds(layout: PrintLayout): [number, number, number, number] {
  const l = layout as unknown as { page: { widthMm: number; heightMm: number }; map: { center: [number, number]; scale: number; bearing?: number; margins?: number[] } };
  const [mt, mr, mb, ml] = (l.map.margins?.length === 4 ? l.map.margins : [15, 10, 15, 10]) as [number, number, number, number];
  const w = l.page.widthMm - ml - mr;
  const h = l.page.heightMm - mt - mb;
  const [lon, lat] = l.map.center;
  const mpp = l.map.scale / 1000 / Math.cos((lat * Math.PI) / 180);
  const [cx, cy] = merc(lon, lat);
  const b = ((l.map.bearing ?? 0) * Math.PI) / 180;
  const [c, s] = [Math.abs(Math.cos(b)), Math.abs(Math.sin(b))];
  const [hw, hh] = [(w / 2) * mpp, (h / 2) * mpp];
  const [ex, ey] = [hw * c + hh * s, hw * s + hh * c];
  return [cx - ex, cy - ey, cx + ex, cy + ey];
}

const MAX_PX = 4096;

/** Render the on-screen basemap for a layout; null when the installed basemap (or none) is shown. */
export async function renderPrintBasemap(ws: Workspace, layout: PrintLayout, dpi: number): Promise<PrintBasemap | null> {
  const s = ws.getState();
  const base = s.baseStyle;
  if (!base || s.doc.basemap === "none" || !s.basemapStatus || s.basemapStatus.plan.mode === "installed") return null;
  ensureMapLibre();
  const l = layout as unknown as { map: { scale: number; center: [number, number] } };
  const wb = frameBounds(layout);
  const mpp = l.map.scale / 1000 / Math.cos((l.map.center[1] * Math.PI) / 180);
  // Metres (Web Mercator) per image pixel, capped so the image stays within MAX_PX per side.
  let res = (mpp * 25.4) / dpi;
  res = Math.max(res, (wb[2] - wb[0]) / MAX_PX, (wb[3] - wb[1]) / MAX_PX);
  const W = Math.max(16, Math.ceil((wb[2] - wb[0]) / res));
  const H = Math.max(16, Math.ceil((wb[3] - wb[1]) / res));
  // Labels and line widths keep their on-screen size on paper (a 96 dpi screen).
  const pr = Math.max(1, Math.min(4, dpi / 96, W / 256, H / 256));
  const cssRes = res * pr;
  const zoom = Math.log2((2 * Math.PI * R) / (512 * cssRes));
  const [cx, cy] = [(wb[0] + wb[2]) / 2, (wb[1] + wb[3]) / 2];
  const host = document.createElement("div");
  host.style.cssText = `position:fixed;left:-100000px;top:0;width:${W / pr}px;height:${H / pr}px;pointer-events:none;`;
  document.body.appendChild(host);
  const map = new MlMap({
    container: host,
    style: {
      version: 8,
      glyphs: glyphsTemplate(s.transport.resourceUrl(s.catalog.glyphs), base.glyphs),
      ...(base.sprite ? { sprite: base.sprite } : {}),
      sources: base.sources,
      layers: base.layers,
    },
    center: unmerc(cx, cy),
    zoom,
    bearing: 0,
    pitch: 0,
    interactive: false,
    attributionControl: false,
    pixelRatio: pr,
    fadeDuration: 0,
    canvasContextAttributes: { preserveDrawingBuffer: true },
  });
  try {
    await new Promise<void>((resolve) => {
      const t = setTimeout(resolve, 25_000);
      map.once("idle", () => {
        clearTimeout(t);
        resolve();
      });
    });
    const canvas = map.getCanvas();
    const png = canvas.toDataURL("image/png");
    // The image covers exactly W × H pixels of `res` metres around the frame centre.
    const halfW = (canvas.width * res) / 2;
    const halfH = (canvas.height * res) / 2;
    return { png, bounds: [cx - halfW, cy - halfH, cx + halfW, cy + halfH], attribution: base.attribution.replace(/<[^>]+>/g, "").replace(/\s+/g, " ").trim(), name: "basemap" };
  } finally {
    map.remove();
    host.remove();
  }
}
