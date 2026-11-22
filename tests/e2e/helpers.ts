import { type Page, expect } from "@playwright/test";
import geodesic from "geographiclib-geodesic";

const { Geodesic } = geodesic;

export const MAP = '[data-testid="map"]';

export async function waitMapIdle(page: Page, timeout = 30_000): Promise<void> {
  await page.waitForSelector(`${MAP}[data-idle="1"]`, { timeout });
  await page.waitForTimeout(250);
  await page.waitForSelector(`${MAP}[data-idle="1"]`, { timeout });
}

type MapLike = {
  getCenter(): { lng: number; lat: number };
  getZoom(): number;
  getBearing(): number;
  project(p: [number, number]): { x: number; y: number };
  unproject(p: [number, number]): { lng: number; lat: number };
  queryRenderedFeatures(a?: unknown, b?: unknown): Array<{ id?: number; layer: { id: string }; geometry: { type: string; coordinates: unknown } }>;
  getStyle(): { layers: Array<{ id: string; source?: string; "source-layer"?: string; paint?: Record<string, unknown>; layout?: Record<string, unknown> }>; sources: Record<string, unknown> };
  getCanvas(): HTMLCanvasElement;
  jumpTo(o: unknown): void;
};

export async function mapState(page: Page) {
  return page.locator(MAP).evaluate((el) => {
    const m = (el as unknown as { __map: MapLike }).__map;
    const c = m.getCenter();
    return { center: [c.lng, c.lat] as [number, number], zoom: m.getZoom(), bearing: m.getBearing(), layers: m.getStyle().layers.map((l) => l.id), sources: Object.keys(m.getStyle().sources) };
  });
}

export async function styleLayer(page: Page, id: string) {
  return page.locator(MAP).evaluate((el, lid) => (el as unknown as { __map: MapLike }).__map.getStyle().layers.find((l) => l.id === lid) ?? null, id);
}

/**
 * Fill opacity of a layer's unselected features. Fill layers use
 * ["case", <selected>, <highlight opacity>, <opacity>]; a plain number is returned as is.
 */
export function unselectedFillOpacity(layer: { paint?: Record<string, unknown> } | null): number | null {
  const v = layer?.paint?.["fill-opacity"];
  if (typeof v === "number") return v;
  return Array.isArray(v) && typeof v[v.length - 1] === "number" ? (v[v.length - 1] as number) : null;
}

/** Single-colour polygon fills draw at this share of the layer opacity (see style.ts). */
export const SINGLE_FILL_OPACITY = 0.65;

export async function jumpTo(page: Page, center: [number, number], zoom: number) {
  await page.locator(MAP).evaluate((el, a) => (el as unknown as { __map: MapLike }).__map.jumpTo({ center: a.center, zoom: a.zoom, bearing: 0 }), { center, zoom });
  await waitMapIdle(page);
}

/** Viewport pixel (page coordinates) of a rendered feature whose hit-test returns that same feature. */
/** A screen point on exactly one rendered feature of a `*<layerSuffix>` layer, optionally of
 * one vector-tile source layer (e.g. "buildings", so an identify task is not met by water). */
export async function featurePoint(page: Page, layerSuffix: string, sourceLayer?: string): Promise<{ x: number; y: number; id: number }> {
  const box = await page.locator(MAP).boundingBox();
  const hit = await page.locator(MAP).evaluate((el, [suffix, srcLayer]) => {
    const m = (el as unknown as { __map: MapLike }).__map;
    const layers = m
      .getStyle()
      .layers.filter((l) => l.id.startsWith("u-") && l.id.endsWith(suffix as string) && (!srcLayer || l["source-layer"] === srcLayer))
      .map((l) => l.id);
    const canvas = m.getCanvas();
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    for (let gy = 0.35; gy <= 0.75; gy += 0.05) {
      for (let gx = 0.3; gx <= 0.75; gx += 0.03) {
        const p: [number, number] = [w * gx, h * gy];
        const fs = m.queryRenderedFeatures(p, { layers });
        const f = fs[0];
        if (f && typeof f.id === "number" && f.layer.id.endsWith(suffix as string)) {
          // make sure nothing queryable sits above it at this pixel
          // Identify uses a ±4 px tolerance box: only accept points where that box holds just this feature.
          const qs = m.getStyle().layers.filter((l) => l.id.startsWith("u-") && (l.id.endsWith("-fill") || l.id.endsWith("-line") || l.id.endsWith("-circle"))).map((l) => l.id);
          const all = m.queryRenderedFeatures([[p[0] - 6, p[1] - 6], [p[0] + 6, p[1] + 6]], { layers: qs });
          if (all.length > 0 && all.every((x) => x.id === f.id)) return { x: p[0], y: p[1], id: f.id };
        }
      }
    }
    return null;
  }, [layerSuffix, sourceLayer ?? ""] as const);
  expect(hit, `no rendered feature for *${layerSuffix}`).not.toBeNull();
  return { x: (box?.x ?? 0) + (hit?.x ?? 0), y: (box?.y ?? 0) + (hit?.y ?? 0), id: hit?.id ?? -1 };
}

export async function unproject(page: Page, x: number, y: number): Promise<[number, number]> {
  const box = await page.locator(MAP).boundingBox();
  return page.locator(MAP).evaluate((el, p) => {
    const ll = (el as unknown as { __map: MapLike }).__map.unproject([p.x, p.y]);
    return [ll.lng, ll.lat] as [number, number];
  }, { x: x - (box?.x ?? 0), y: y - (box?.y ?? 0) });
}

export async function mapBox(page: Page) {
  const b = await page.locator(MAP).boundingBox();
  if (!b) throw new Error("map not visible");
  return b;
}

export function geodesicDistance(a: [number, number], b: [number, number]): number {
  return Geodesic.WGS84.Inverse(a[1], a[0], b[1], b[0]).s12 ?? 0;
}

export function selectionTotal(text: string): number {
  const m = text.match(/(\d+) features? selected/);
  return m ? Number(m[1]) : 0;
}

export function randomCredentials() {
  const r = () => Math.random().toString(36).slice(2, 10);
  return { email: `e2e-${Date.now()}-${r()}@solvor.test`, password: `pw-${r()}-${r()}-${r()}` };
}
