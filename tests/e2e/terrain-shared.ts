/**
 * Terrain checks shared by the web and desktop specs. Each target supplies an adapter for its
 * transport (HTTP API or Tauri commands); the checks and the facts written for the gate are
 * identical, so the gate can compare both targets with the oracles and with each other.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { type Page, expect } from "@playwright/test";
import { MAP, jumpTo, waitMapIdle } from "./helpers";

export type Job = { id: string; state: string; result: { outputs: string[]; digest: string; stats: Record<string, unknown> } | null; error: { message: string; code: string } | null };
export type Dataset = { id: string; name: string; kind: string };

export interface Adapter {
  datasets(): Promise<Dataset[]>;
  submit(name: string, spec: Record<string, unknown>): Promise<Job>;
  get(id: string): Promise<Job>;
  value(id: string, lon: number, lat: number): Promise<{ bands?: Array<{ value: number | null }> }>;
  /** Export a raster to GeoTIFF; returns a local file path. */
  exportTif(id: string, name: string): Promise<string>;
  profile(req: Record<string, unknown>): Promise<Record<string, unknown>>;
  memory(): Promise<number | null>;
}

/** Collect garbage through the DevTools protocol so memory samples compare like with like. */
async function settle(page: Page) {
  try {
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("HeapProfiler.collectGarbage");
    await cdp.detach();
  } catch {
    // not available: sample anyway
  }
  await page.waitForTimeout(1500);
}

export function record(target: string, v: Record<string, unknown>) {
  const f = process.env.SOLVOR_TERRAIN_OUT;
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

export async function run(a: Adapter, page: Page, name: string, spec: Record<string, unknown>): Promise<Job> {
  const j0 = await a.submit(name, spec);
  for (let i = 0; i < 600; i++) {
    const j = await a.get(j0.id);
    if (j.state === "succeeded") return j;
    if (j.state === "failed" || j.state === "cancelled") throw new Error(`${name}: ${j.error?.code} ${j.error?.message}`);
    await page.waitForTimeout(500);
  }
  throw new Error(`${name} did not finish`);
}

const env = (k: string) => JSON.parse(process.env[k] ?? "null");

/** Terrain analysis (TERRAIN-01..03) on the imported DEMs. */
export async function analyses(target: string, a: Adapter, page: Page) {
  const ds = await a.datasets();
  const by = (prefix: string) => ds.find((d) => d.name.startsWith(prefix)) as Dataset;
  const fiesole = by("dem_firenze_fiesole");
  const valley = by("synthetic_valley_dem");
  const plane = by("plane-dem");
  expect(fiesole && valley && plane, `imported DEMs: ${ds.map((d) => d.name).join(", ")}`).toBeTruthy();
  const ref = (id: string) => ({ kind: "dataset", id });
  const m = { verticalUnits: "m" };
  // Hillshade and slope of the real DEM (geographic: resampled to UTM with bilinear).
  const hs = await run(a, page, "Hillshade Fiesole", { tool: "hillshade", input: ref(fiesole.id), options: { ...m, resampling: "bilinear" } });
  const sl = await run(a, page, "Slope Fiesole", { tool: "slope", input: ref(fiesole.id), options: { ...m, resampling: "bilinear" } });
  const hillshadeFile = await a.exportTif(hs.result?.outputs[0] ?? "", `${target}-hillshade.tif`);
  // The analytic plane (units recorded in the file).
  const [plon, plat] = env("SOLVOR_TERRAIN_PLANE_LONLAT") as [number, number];
  const phs = await run(a, page, "Hillshade plane", { tool: "hillshade", input: ref(plane.id) });
  const psl = await run(a, page, "Slope plane", { tool: "slope", input: ref(plane.id) });
  const planeHillshade = (await a.value(phs.result?.outputs[0] ?? "", plon, plat)).bands?.[0]?.value ?? null;
  const planeSlope = (await a.value(psl.result?.outputs[0] ?? "", plon, plat)).bands?.[0]?.value ?? null;
  // Hydrology on the synthetic valley, in memory and disk-backed.
  const acc = await run(a, page, "Accumulation valley", { tool: "flowAccumulation", input: ref(valley.id), options: m });
  const accDisk = await run(a, page, "Accumulation valley (disk)", { tool: "flowAccumulation", input: ref(valley.id), memoryMb: 0, options: m });
  const accFile = await a.exportTif(acc.result?.outputs[0] ?? "", `${target}-accumulation.tif`);
  const outlet = env("SOLVOR_TERRAIN_OUTLET") as [number, number];
  const ws = await run(a, page, "Valley basin", { tool: "watershed", input: ref(valley.id), outlet, snapM: 5, options: m });
  const st = await run(a, page, "Valley streams", { tool: "streams", input: ref(valley.id), thresholdCells: 30, options: m });
  // A profile across the real DEM at a 30 m interval.
  const profile = await a.profile({ line: [[11.262, 43.792], [11.335, 43.828]], intervalM: 30, interpolation: "bilinear", source: `user:${fiesole.id}` });
  const s = acc.result?.stats ?? {};
  record(target, {
    hillshadeFile,
    planeHillshade,
    planeSlope,
    profile,
    hydro: {
      accFile,
      basinCells: ws.result?.stats.basinCells,
      basinAreaM2: ws.result?.stats.basinAreaM2,
      clippedUpstream: ws.result?.stats.clippedUpstream,
      links: st.result?.stats.links,
      streamLengthM: st.result?.stats.totalLengthM,
      balanced: (s.conservation as { balanced: boolean } | undefined)?.balanced,
      diskBacked: accDisk.result?.stats.diskBacked,
      diskDigestEqual: accDisk.result?.digest === acc.result?.digest,
    },
    digests: { hillshade: hs.result?.digest, slope: sl.result?.digest, accumulation: acc.result?.digest, watershed: ws.result?.digest, streams: st.result?.digest },
  });
}

type MapLike = {
  getStyle(): { terrain?: unknown; layers: Array<{ id: string }>; sources: Record<string, unknown> };
  queryRenderedFeatures(o: { layers: string[] }): unknown[];
  project(l: [number, number]): { x: number; y: number };
  jumpTo(o: Record<string, unknown>): void;
  rotateTo(b: number, o: Record<string, unknown>): void;
  getBearing(): number;
};

/** TERRAIN-04: 3D terrain and buildings from local resources, interaction and memory. */
export async function scene3d(target: string, a: Adapter, page: Page, nav: (name: string) => Promise<void>, requests: string[], local: RegExp) {
  const buildings = env("SOLVOR_TERRAIN_BUILDINGS") as { mapped: { point: [number, number]; height: number }; estimated: { point: [number, number]; estimatedM: number } };
  await jumpTo(page, [4.3585, 52.0115], 16);
  await settle(page);
  const memBefore = await a.memory();
  if (!(await page.getByTestId("terrain-panel").isVisible())) await nav("Terrain");
  const panel = page.getByTestId("terrain-panel");
  await expect(panel.getByTestId("elevation-source").first()).toBeVisible({ timeout: 30_000 });
  const start = requests.length;
  await panel.getByTestId("view3d-toggle").check();
  await panel.getByLabel("Terrain source").selectOption("public:copernicus.elevation");
  await page.locator(MAP).evaluate((el) => (el as unknown as { __map: MapLike }).__map.jumpTo({ center: [4.3585, 52.0115], zoom: 16, pitch: 60, bearing: 30 }));
  await waitMapIdle(page, 60_000);
  const state = await page.locator(MAP).evaluate((el) => {
    const m = (el as unknown as { __map: MapLike }).__map;
    const s = m.getStyle();
    return { terrain: s.terrain ?? null, extrusionLayer: s.layers.some((l) => l.id === "u3d-buildings"), extruded: m.queryRenderedFeatures({ layers: ["u3d-buildings"] }).length };
  });
  expect(state.terrain).not.toBeNull();
  expect(state.extruded).toBeGreaterThan(0);
  const terrainReqs = requests.slice(start).filter((u) => u.includes("terrain"));
  // Interaction: frame times while orbiting for 3 s.
  const frames = await page.locator(MAP).evaluate(async (el) => {
    const m = (el as unknown as { __map: MapLike }).__map;
    const times: number[] = [];
    let last = performance.now();
    let on = true;
    const tick = (t: number) => {
      times.push(t - last);
      last = t;
      if (on) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
    m.rotateTo(m.getBearing() + 120, { duration: 3000 });
    await new Promise((r) => setTimeout(r, 3200));
    on = false;
    const s = times.slice(2).sort((x, y) => x - y);
    return { frames: s.length, p50: s[Math.floor(s.length * 0.5)] ?? null, p95: s[Math.floor(s.length * 0.95)] ?? null, max: s[s.length - 1] ?? null };
  });
  await waitMapIdle(page, 60_000);
  await settle(page);
  const memDuring = await a.memory();
  // Building heights: a mapped one and an estimate from storeys.
  const popupAt = async (pt: [number, number]) => {
    await page.locator(MAP).evaluate((el, p) => (el as unknown as { __map: MapLike }).__map.jumpTo({ center: p, zoom: 18.5, pitch: 0, bearing: 0 }), pt);
    await waitMapIdle(page, 60_000);
    const box = await page.locator(MAP).boundingBox();
    const xy = await page.locator(MAP).evaluate((el, p) => (el as unknown as { __map: MapLike }).__map.project(p), pt);
    await page.mouse.click((box?.x ?? 0) + xy.x, (box?.y ?? 0) + xy.y);
    await expect(page.getByTestId("building-height")).toBeVisible({ timeout: 20_000 });
    const t = (await page.getByTestId("building-height").textContent()) ?? "";
    await page.getByTestId("feature-popup").getByLabel("Close").click();
    return t;
  };
  const mappedText = await popupAt(buildings.mapped.point);
  const estimatedText = await popupAt(buildings.estimated.point);
  // Leave 3D: terrain, its source and the extrusion layer are dropped.
  if (!(await page.getByTestId("terrain-panel").isVisible())) await nav("Terrain");
  await page.getByTestId("terrain-panel").getByTestId("view3d-toggle").uncheck();
  await waitMapIdle(page, 60_000);
  const afterLeave = await page.locator(MAP).evaluate((el) => {
    const s = (el as unknown as { __map: MapLike }).__map.getStyle();
    return { terrain: s.terrain ?? null, extrusionLayer: s.layers.some((l) => l.id === "u3d-buildings"), terrainSource: "terrain3d" in s.sources };
  });
  // The same 2D view as before 3D.
  await page.locator(MAP).evaluate((el) => (el as unknown as { __map: MapLike }).__map.jumpTo({ center: [4.3585, 52.0115], zoom: 16, pitch: 0, bearing: 0 }));
  await waitMapIdle(page, 60_000);
  await settle(page);
  const memAfter = await a.memory();
  const external = requests.filter((u) => !local.test(u));
  record(target, {
    view3d: {
      terrainTiles: terrainReqs.length,
      terrainSample: terrainReqs[0] ?? null,
      extrudedFeatures: state.extruded,
      frames,
      memory: { before: memBefore, during: memDuring, after: memAfter },
      mappedText,
      estimatedText,
      afterLeave,
      externalRequests: external.slice(0, 5),
    },
  });
}
