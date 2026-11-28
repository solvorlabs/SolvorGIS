/**
 * Cartography checks shared by the web and desktop specs: linked imagery comparison, a chart that
 * filters the map, the style editor and legend, the print layout (preview and every export
 * format) and the style/legend handoffs. Each target supplies an adapter for its transport and
 * writes the same facts, so tests/gates/cartography/gate.py validates both with the same oracles and
 * compares them (hosted output on matching inputs).
 */
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { type Page, expect } from "@playwright/test";
import { waitMapIdle } from "./helpers";

type Any = Record<string, unknown> & { [k: string]: any }; // eslint-disable-line @typescript-eslint/no-explicit-any

export const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
export const RASTERS = path.join(ROOT, "fixtures", "small", "raster");
export const S2 = ["s2_firenze_2025-06-13_tci.tif", "s2_firenze_2025-09-19_tci.tif"].map((f) => path.join(RASTERS, f));
const FIRENZE: [number, number] = [11.2558, 43.7696];

export interface Adapter {
  target: "web" | "desktop";
  projectId(): string;
  importFile(file: string): Promise<{ id: string; name: string }>;
  getDoc(): Promise<{ revision: number; document: Any }>;
  saveDoc(doc: Any, baseRevision: number): Promise<void>;
  /** Open the project again in the UI (fresh store from the saved document). */
  reopen(): Promise<void>;
  aggregate(source: Any, req: Any): Promise<Any>;
  /** Run a UI action that produces a file; returns its local path. */
  captureFile(page: Page, action: () => Promise<void>, label: string): Promise<string>;
}

export function record(target: string, v: Record<string, unknown>) {
  const f = process.env.SOLVOR_CARTOGRAPHY_OUT;
  if (!f) return;
  let all: Record<string, Record<string, unknown>>;
  try {
    all = JSON.parse(readFileSync(f, "utf8"));
  } catch {
    all = {};
  }
  all[target] = { ...(all[target] ?? {}), ...v };
  writeFileSync(f, JSON.stringify(all, null, 1));
}

type MapLike = {
  getCenter(): { lng: number; lat: number };
  getZoom(): number;
  getBearing(): number;
  jumpTo(o: unknown, e?: unknown): void;
  on(t: string, f: (e: Any) => void): void;
  off(t: string, f: (e: Any) => void): void;
  getStyle(): { layers: Array<{ id: string; type: string; layout?: Any; filter?: unknown }> };
  getFilter(id: string): unknown;
  queryRenderedFeatures(o?: unknown): Array<{ properties: Any; layer: { id: string } }>;
};

const RIGHT = '[data-testid="map-right"]';

async function camera(page: Page, sel: string) {
  return page.locator(sel).evaluate((el) => {
    const m = (el as unknown as { __map: MapLike }).__map;
    const c = m.getCenter();
    return { center: [c.lng, c.lat] as [number, number], zoom: m.getZoom(), bearing: m.getBearing() };
  });
}

async function waitIdle(page: Page, sel: string) {
  await page.waitForSelector(`${sel}[data-idle="1"]`, { timeout: 60_000 });
  await page.waitForTimeout(300);
  await page.waitForSelector(`${sel}[data-idle="1"]`, { timeout: 60_000 });
}

const same = (a: { center: number[]; zoom: number; bearing: number }, b: { center: number[]; zoom: number; bearing: number }) =>
  Math.abs((a.center[0] ?? 0) - (b.center[0] ?? 0)) < 1e-7 && Math.abs((a.center[1] ?? 0) - (b.center[1] ?? 0)) < 1e-7 && Math.abs(a.zoom - b.zoom) < 1e-7 && Math.abs(a.bearing - b.bearing) < 1e-6;

function leaves(tree: Any[]): Any[] {
  return tree.flatMap((n) => (n.kind === "group" ? leaves(n.children) : [n]));
}

/** Linked imagery comparison: two Sentinel-2 dates, one per pane. */
export async function comparison(a: Adapter, page: Page, opts: { narrow: boolean }) {
  const [d1, d2] = [await a.importFile(S2[0] as string), await a.importFile(S2[1] as string)];
  const { revision, document } = await a.getDoc();
  const l1 = { kind: "layer", id: "lyr-s2-june", name: "Sentinel-2 13 June 2025", visible: true, opacity: 1, source: { userDatasetId: d1.id } };
  const l2 = { kind: "layer", id: "lyr-s2-sept", name: "Sentinel-2 19 September 2025", visible: false, opacity: 1, source: { userDatasetId: d2.id } };
  document.layerTree = [{ kind: "group", id: "grp-compare", name: "Comparison", visible: true, expanded: true, children: [l1, l2] }, ...document.layerTree];
  document.views = [{ id: "main", center: FIRENZE, zoom: 13, bearing: 0, pitch: 0 }];
  document.comparison = { enabled: true, linked: true, orientation: "side", active: "left", right: { basemap: "none", layers: [l2.id] } };
  await a.saveDoc(document, revision);
  await a.reopen();
  await waitIdle(page, RIGHT);
  const styles = await page.evaluate(() => {
    const vis = (sel: string) => {
      const m = (document.querySelector(sel) as unknown as { __map: MapLike }).__map;
      return m
        .getStyle()
        .layers.filter((l) => l.type === "raster" && l.id.startsWith("u-lyr-s2"))
        .map((l) => [l.id, l.layout?.visibility ?? "visible"])
        .sort((x, y) => String(x[0]).localeCompare(String(y[0])));
    };
    return { left: vis('[data-testid="map"]'), right: vis('[data-testid="map-right"]') };
  });
  expect(styles.left).toEqual([["u-lyr-s2-june-raster", "visible"], ["u-lyr-s2-sept-raster", "none"]]);
  expect(styles.right).toEqual([["u-lyr-s2-june-raster", "none"], ["u-lyr-s2-sept-raster", "visible"]]);

  // Linked: a move of either pane is followed by the other; one move, one follow (no echo).
  const counts = await page.evaluate(async () => {
    const L = (document.querySelector('[data-testid="map"]') as unknown as { __map: MapLike }).__map;
    const R = (document.querySelector('[data-testid="map-right"]') as unknown as { __map: MapLike }).__map;
    // Tagged moves are the linker's follow-ups; untagged ones are a pane's own (or a resize).
    const c = { leftOwn: 0, leftFollow: 0, rightOwn: 0, rightFollow: 0 };
    const fl = (e: Any) => (e.solvorSync ? c.leftFollow++ : c.leftOwn++);
    const stacks: string[] = [];
    const fr = (e: Any) => {
      if (e.solvorSync) c.rightFollow++;
      else {
        c.rightOwn++;
        stacks.push((new Error().stack ?? "").split(String.fromCharCode(10)).slice(2, 12).map((x) => x.trim().slice(0, 90)).join(" | "));
      }
    };
    L.on("move", fl);
    R.on("move", fr);
    L.jumpTo({ center: [11.262, 43.772], zoom: 14.25, bearing: 15 });
    await new Promise((r) => setTimeout(r, 1500));
    L.off("move", fl);
    R.off("move", fr);
    return { ...c, stacks };
  });
  const afterLeft = { left: await camera(page, '[data-testid="map"]'), right: await camera(page, RIGHT) };
  expect(same(afterLeft.left, afterLeft.right), JSON.stringify(afterLeft)).toBe(true);
  // One move of the left pane: exactly one coalesced follow of the right pane, and no follow-up
  // sent back to the left pane (no echo).
  expect(counts.rightFollow).toBe(1);
  expect(counts.leftFollow, JSON.stringify(counts)).toBe(0);
  // A real drag in the right pane moves the left pane.
  const box = await page.locator(RIGHT).boundingBox();
  if (!box) throw new Error("right pane has no box");
  const [x0, y0] = [box.x + box.width / 2, box.y + box.height / 2];
  await page.mouse.move(x0, y0);
  await page.mouse.down();
  await page.waitForTimeout(150);
  for (let i = 1; i <= 20; i++) {
    await page.mouse.move(x0 - 6 * i, y0 + 3 * i);
    await page.waitForTimeout(16);
  }
  await page.mouse.up();
  await page.waitForTimeout(1200);
  const afterRight = { left: await camera(page, '[data-testid="map"]'), right: await camera(page, RIGHT) };
  expect(same(afterRight.left, afterRight.right), JSON.stringify(afterRight)).toBe(true);
  expect(Math.abs(afterRight.right.center[0] - afterLeft.right.center[0])).toBeGreaterThan(1e-4);
  await expect(page.locator(".pane.right")).toHaveClass(/active/);

  // Unlinked: each pane keeps its own view; the setting, the right view and the active pane
  // are saved and restored with the project.
  await page.getByTestId("open-compare").click();
  await page.getByTestId("compare-linked").uncheck();
  await page.locator('[data-testid="map"]').evaluate((el) => (el as unknown as { __map: MapLike }).__map.jumpTo({ center: [11.25, 43.765], zoom: 13.5, bearing: 0 }));
  await page.waitForTimeout(1200);
  const unlinked = { left: await camera(page, '[data-testid="map"]'), right: await camera(page, RIGHT) };
  expect(same(unlinked.right, afterRight.right), JSON.stringify(unlinked)).toBe(true);
  await page.locator(RIGHT).evaluate((el) => (el as unknown as { __map: MapLike }).__map.jumpTo({ center: [11.27, 43.775], zoom: 14, bearing: -10 }));
  await page.waitForTimeout(800);
  await page.locator(".pane.right").click({ position: { x: 20, y: 120 } });
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 20_000 });
  await a.reopen();
  await waitIdle(page, RIGHT);
  const restored = { left: await camera(page, '[data-testid="map"]'), right: await camera(page, RIGHT) };
  const saved = (await a.getDoc()).document.comparison as Any;
  expect(saved).toMatchObject({ enabled: true, linked: false, active: "right" });
  expect(Math.abs(restored.right.center[0] - 11.27)).toBeLessThan(1e-4);
  expect(Math.abs(restored.right.bearing + 10)).toBeLessThan(0.1);
  expect(Math.abs(restored.left.center[0] - 11.25)).toBeLessThan(1e-4);
  await expect(page.locator(".pane.right")).toHaveClass(/active/);
  let stacked: boolean | null = null;
  if (opts.narrow) {
    await a.getDoc().then(({ revision: r, document: d }) => a.saveDoc({ ...d, comparison: { ...d.comparison, orientation: "auto", linked: true } }, r));
    await page.setViewportSize({ width: 600, height: 900 });
    await a.reopen();
    await waitIdle(page, RIGHT);
    stacked = await page.locator('[data-testid="map-split"]').evaluate((el) => getComputedStyle(el).flexDirection === "column");
    expect(stacked).toBe(true);
    await page.setViewportSize({ width: 1440, height: 900 });
  }
  // Leave the comparison off for the rest of the run.
  const cur = await a.getDoc();
  await a.saveDoc({ ...cur.document, comparison: { ...cur.document.comparison, enabled: false, linked: true } }, cur.revision);
  record(a.target, { comparison: { styles, linked: afterLeft, dragFollow: afterRight, moveEvents: counts, unlinked, restored, saved, stacked } });
}

/** A chart filters the map through an explicit filter; the source chart is not filtered. */
export async function chartFilter(a: Adapter, page: Page) {
  const { document } = await a.getDoc();
  const buildings = leaves(document.layerTree as Any[]).find((n) => n.source?.datasetLogicalId === "osm.buildings");
  expect(buildings).toBeTruthy();
  await a.reopen();
  await page.locator('[data-testid="map"]').evaluate((el) => (el as unknown as { __map: MapLike }).__map.jumpTo({ center: [4.3577, 52.0118], zoom: 16, bearing: 0 }));
  await waitMapIdle(page, 60_000);
  await page.getByTestId("open-dashboard").click();
  const chart = page.getByTestId("chart-chart-buildings");
  await expect(chart.locator('.bar[data-key="house"]')).toBeVisible({ timeout: 60_000 });
  const before = await chart.locator(".bar").evaluateAll((els) => els.map((e) => e.getAttribute("aria-label")));
  // A second chart of the same layer (histogram of levels) shows the filtered numbers.
  await page.getByTestId("add-chart").click();
  await page.getByTestId("chart-layer").selectOption(buildings?.id as string);
  await page.getByTestId("chart-type").selectOption("histogram");
  await page.getByTestId("chart-field").selectOption("levels");
  await page.getByTestId("chart-save").click();
  await expect(page.locator(".widget").nth(2).locator(".bar").first()).toBeVisible({ timeout: 60_000 });
  const totalText = async () => (await page.locator(".widget").nth(2).locator("p.muted").last().textContent()) ?? "";
  const unfiltered = await totalText();

  await chart.locator('.bar[data-key="house"]').click();
  await expect(page.getByTestId("filter-chip")).toContainText("house");
  await waitMapIdle(page, 60_000);
  const mapCheck = await page.locator('[data-testid="map"]').evaluate((el, lid) => {
    const m = (el as unknown as { __map: MapLike }).__map;
    const id = `u-${lid}-fill`;
    const feats = m.queryRenderedFeatures({ layers: [id] });
    return { filter: JSON.stringify(m.getFilter(id)), rendered: feats.length, allHouse: feats.every((f) => f.properties.class === "house") };
  }, buildings?.id as string);
  expect(mapCheck.filter).toContain('"house"');
  expect(mapCheck.rendered).toBeGreaterThan(0);
  expect(mapCheck.allHouse).toBe(true);
  // No feedback loop: the source chart keeps every bar and value.
  await page.waitForTimeout(1000);
  const after = await chart.locator(".bar").evaluateAll((els) => els.map((e) => e.getAttribute("aria-label")));
  expect(after).toEqual(before);
  await expect.poll(totalText, { timeout: 30_000 }).not.toBe(unfiltered);
  const filtered = await totalText();
  const oracle = await a.aggregate({ kind: "public", logicalId: "osm.buildings" }, { type: "histogram", field: "levels", bins: 10, filter: [{ field: "class", op: "eq", value: "house" }] });
  expect(filtered).toContain(`${(oracle.total as number).toLocaleString("en-US")} features`);
  // Accessible data view.
  await page.getByTestId("chart-table-chart-buildings").click();
  const rows = await page.getByTestId("chart-data-chart-buildings").locator("tbody tr").count();
  expect(rows).toBeGreaterThan(3);
  await page.getByTestId("chart-table-chart-buildings").click();
  // Reset.
  await page.getByTestId("filter-reset").click();
  await expect(page.getByTestId("filter-chip")).toHaveCount(0);
  await waitMapIdle(page, 60_000);
  const cleared = await page.locator('[data-testid="map"]').evaluate((el, lid) => JSON.stringify((el as unknown as { __map: MapLike }).__map.getFilter(`u-${lid}-fill`) ?? null), buildings?.id as string);
  expect(cleared).not.toContain('"house"');
  await expect.poll(totalText, { timeout: 30_000 }).toBe(unfiltered);
  record(a.target, { chart: { before: before.slice(0, 3), map: mapCheck, filteredTotal: filtered, unfilteredTotal: unfiltered, oracleTotal: oracle.total, tableRows: rows } });
}

/** Style editor: categorized buildings and labels; the legend shows the same classes. */
export async function styleEditor(a: Adapter, page: Page) {
  await page.getByRole("button", { name: "Buildings", exact: true }).first().click();
  await page.getByTestId("renderer-type").selectOption("categorized");
  await expect(page.getByTestId("symbology-message")).toContainText("distinct values", { timeout: 60_000 });
  await expect(page.getByTestId("renderer-field")).toHaveValue("class");
  const legend = await page.getByTestId("layer-legend").locator("li").allTextContents();
  expect(legend[0]).toBe("house");
  expect(legend.at(-2)).toBe("Other");
  expect(legend.at(-1)).toBe("No data");
  await page.getByTestId("label-expression").fill("{name}");
  await page.getByTestId("label-expression").press("Enter");
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 20_000 });
  const doc = (await a.getDoc()).document;
  const b = leaves(doc.layerTree as Any[]).find((n) => n.source?.datasetLogicalId === "osm.buildings");
  expect(b?.style?.renderer?.type).toBe("categorized");
  expect(b?.style?.label?.expression).toBe("{name}");
  record(a.target, { style: { legend, categories: (b?.style?.renderer?.categories as Any[]).length } });
}

const FORMATS = ["pdf", "svg", "png", "jpeg", "geotiff"] as const;

/** Print layout: A3 page, preview from the same scene, every export format. */
export async function printAndExport(a: Adapter, page: Page) {
  await page.getByTestId("open-print").click();
  await expect(page.getByTestId("layout-select")).toBeVisible();
  const preview = page.getByTestId("print-preview");
  await expect(preview).toBeVisible({ timeout: 60_000 });
  const a4 = await preview.getAttribute("data-digest");
  // Page size change: A3 landscape; corner-anchored elements keep their offsets.
  const beforeEls = ((await a.getDoc()).document.layouts as Any[])[0]?.elements;
  await page.getByTestId("page-preset").selectOption("A3");
  await expect(page.getByTestId("page-width")).toHaveValue("420");
  await expect.poll(async () => preview.getAttribute("data-digest"), { timeout: 60_000 }).not.toBe(a4);
  const digest = await preview.getAttribute("data-digest");
  const report = await page.getByTestId("preview-report").textContent();
  await page.getByTestId("export-dpi").fill("150");
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 20_000 });
  const layout = ((await a.getDoc()).document.layouts as Any[])[0];
  expect(layout?.page).toMatchObject({ preset: "A3", orientation: "landscape", widthMm: 420, heightMm: 297 });
  expect(layout?.elements).toEqual(beforeEls);
  const files: Record<string, string> = {};
  const results: Record<string, string> = {};
  for (const f of FORMATS) {
    files[f] = await a.captureFile(page, () => page.getByTestId(`export-${f}`).click(), f);
    results[f] = (await page.getByTestId("export-result").textContent()) ?? "";
  }
  // Handoffs: style document and legend from the Share panel.
  await page.getByRole("navigation", { name: "Workspace" }).getByRole("button", { name: "Share", exact: true }).click();
  await expect(page.getByTestId("share-attribution")).toContainText("OpenStreetMap");
  const style = await a.captureFile(page, () => page.getByTestId("download-style").click(), "style");
  const legend = await a.captureFile(page, () => page.getByTestId("download-legend").click(), "legend");
  record(a.target, { print: { previewDigestA4: a4, previewDigest: digest, previewReport: report, layout, files, results, dpi: 150 }, handoff: { style, legend } });
}
