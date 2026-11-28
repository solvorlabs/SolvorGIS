/**
 * Phase 8 end-to-end offline acceptance walkthrough (IMPLEMENTATION_PLAN.md, "Verification"):
 * the installed app, from local media, with networking blocked. Started by
 * tests/phase8/walkthrough.py in two sessions (the app is closed and started again between them).
 *
 * @walk1: search a mapped facility and route to it; elevation profile of the route; reachable area
 *   with its population; two Sentinel-2 dates from local files: change, cloud mask and a vegetation
 *   index; slope and flow accumulation from the DEM; a weather station history; chart data from a
 *   layer; edit a local vector with undo and redo; export a map (PDF) and the derived GeoTIFF;
 *   install a region pack and a tool pack from local files and work in the region (search, route).
 * @walk2: reopen the project: layers, edit history and results are intact; routing still works.
 * Every request the app made must be local (the deliberate canary to example.com must fail).
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { type Browser, type Page, chromium, expect, test } from "@playwright/test";
import { waitMapIdle } from "./helpers";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const RASTERS = path.join(ROOT, "fixtures", "small", "raster");
const CDP = process.env.SOLVOR_DESKTOP_CDP ?? "http://127.0.0.1:9333";
const OUT = process.env.SOLVOR_WALK_OUT ?? path.join(ROOT, "tests", "proof-output", "phase8", "walkthrough.json");
const REGION_PACK = process.env.SOLVOR_WALK_REGION_PACK ?? "";
const TOOL_PACK = process.env.SOLVOR_WALK_TOOL_PACK ?? "";
const NAME = "Offline walkthrough";
const LOCAL = /^(https?:\/\/(tauri|ipc|solvor)\.localhost|data:|blob:)/;

type TauriWindow = { __TAURI_INTERNALS__: { invoke(cmd: string, args?: unknown): Promise<unknown> } };
type Job = { id: string; state: string; result?: { outputs?: string[]; stats?: Record<string, unknown>; digest?: string }; error?: { message?: string } };
type Ds = { id: string; name: string; kind: string; revision: number; featureCount?: number };

let browser: Browser;
let page: Page;
let projectId = "";
const requests: string[] = [];
const facts: Record<string, unknown> = existsSync(OUT) ? JSON.parse(readFileSync(OUT, "utf8")) : {};
const record = (k: string, v: unknown) => {
  facts[k] = v;
  writeFileSync(OUT, JSON.stringify(facts, null, 1));
};

test.beforeAll(async () => {
  browser = await chromium.connectOverCDP(CDP);
  const ctx = browser.contexts()[0];
  page = ctx?.pages().find((p) => !p.url().startsWith("devtools")) as Page;
  ctx?.on("request", (r) => requests.push(r.url()));
});
test.afterAll(async () => {
  record(`external_${test.info().title.slice(0, 6)}`, requests.filter((u) => !LOCAL.test(u) && u !== "https://example.com/"));
  await browser?.close();
});

const invoke = <T,>(cmd: string, args?: unknown) =>
  page.evaluate(
    ([c, a]) =>
      (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke(c as string, a).catch((e: unknown) => {
        throw new Error(`${c}: ${typeof e === "object" ? JSON.stringify(e) : String(e)}`);
      }),
    [cmd, args] as const,
  ) as Promise<T>;

async function job(name: string, spec: Record<string, unknown>): Promise<Job> {
  const r = await invoke<{ jobs: Job[] }>("jobs_submit", { projectId, body: { name, steps: [{ spec: { ...spec, options: { ...((spec.options as object) ?? {}), outputName: name } } }] } });
  let j = r.jobs[0] as Job;
  for (let i = 0; i < 600 && j.state !== "succeeded" && j.state !== "failed"; i++) {
    await page.waitForTimeout(500);
    j = await invoke<Job>("jobs_get", { id: j.id });
  }
  expect(j.state, `${name}: ${j.error?.message ?? ""}`).toBe("succeeded");
  return j;
}

async function importFile(file: string): Promise<Ds> {
  const probe = await invoke<{ report: { rasters: Array<{ key: string }>; layers: Array<{ key: string }> } }>("ud_probe_paths", { paths: [file] });
  const key = probe.report.rasters[0]?.key ?? probe.report.layers[0]?.key;
  const r = await invoke<{ dataset: Ds }>("ud_import", { projectId, options: { key } });
  return r.dataset;
}

const ds = (id: string) => ({ kind: "dataset", id });

test("@walk1 the offline walkthrough on the installed app", async () => {
  test.setTimeout(30 * 60_000);
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible({ timeout: 60_000 });
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await page.getByLabel("Project name").fill(NAME);
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 20_000 });
  await waitMapIdle(page);
  projectId = (await invoke<Array<{ id: string; name: string }>>("list_projects")).find((p) => p.name === NAME)?.id ?? "";
  expect(projectId).not.toBe("");
  // Networking is blocked: a deliberate request to the internet fails.
  const canary = await page.evaluate(() => fetch("https://example.com/", { cache: "no-store" }).then(() => "reached", () => "blocked"));
  expect(canary).toBe("blocked");
  requests.splice(0);

  // 1. Search a mapped facility and route to it (Directions, on the installed road graph).
  const box = page.getByRole("combobox").getByRole("searchbox");
  await box.fill("Stadhuis Delft");
  await expect(page.getByRole("option", { name: /Stadhuis Delft/ }).first()).toBeVisible({ timeout: 20_000 });
  const dirTo = page.getByRole("option", { name: "Directions to Stadhuis Delft" });
  await expect(dirTo).toBeVisible({ timeout: 20_000 });
  await dirTo.dispatchEvent("mousedown");
  const panel = page.getByTestId("directions-panel");
  const from = panel.getByTestId("stop-0").getByRole("textbox");
  await from.fill("52.0067, 4.3563");
  const sug = panel.getByTestId("stop-0").getByRole("option").first();
  await expect(sug).toBeVisible({ timeout: 15_000 });
  await sug.dispatchEvent("mousedown");
  await panel.getByRole("button", { name: "Route", exact: true }).click();
  const result = panel.getByTestId("route-result");
  await expect(result).toBeVisible({ timeout: 60_000 });
  const routeM = Number(await result.getAttribute("data-distance"));
  expect(routeM).toBeGreaterThan(300);
  // 2. Elevation profile along the route (Copernicus DEM on this device).
  const prof = await invoke<{ samples: Array<{ elevationM: number | null }> }>("terrain_profile", {
    projectId,
    body: { line: [[4.3563, 52.0067], [4.3579, 52.0116]], intervalM: 20, source: "public:copernicus.elevation" },
  });
  const elev = (prof.samples ?? []).filter((s) => s.elevationM !== null).length;
  expect(elev).toBeGreaterThan(5);
  // 3. Reachable area with its population (installed WorldPop).
  await panel.getByLabel("Minutes").fill("5");
  await panel.getByRole("button", { name: "Find reachable area" }).click();
  await expect(panel.getByTestId("reach-population-row")).toHaveCount(1, { timeout: 180_000 });
  const people = Number(await panel.getByTestId("reach-population-row").first().getAttribute("data-people"));
  expect(people).toBeGreaterThan(100);
  record("route", { metres: routeM, profileSamples: elev, people5min: people });

  // 4. Two Sentinel-2 dates from local files: change, cloud mask and a vegetation index.
  const june = await importFile(path.join(RASTERS, "s2_firenze_2025-06-13.tif"));
  const sept = await importFile(path.join(RASTERS, "s2_firenze_2025-09-19.tif"));
  const mask = await job("September cloud mask", { tool: "cloudMask", input: ds(sept.id), options: { scaling: "s2L2a" } });
  const ndvi = await job("September NDVI", { tool: "index", input: ds(sept.id), index: "ndvi", options: { scaling: "s2L2a" } });
  const ndviJune = await job("June NDVI", { tool: "index", input: ds(june.id), index: "ndvi", options: { scaling: "s2L2a" } });
  const change = await job("NDVI change June to September", { tool: "change", before: ds(ndviJune.result?.outputs?.[0] ?? ""), after: ds(ndvi.result?.outputs?.[0] ?? ""), method: "difference", options: { resampling: "nearest" } });
  record("imagery", { change: change.result?.digest, cloudMask: mask.result?.stats, ndvi: ndvi.result?.digest });

  // 5. Terrain and flow from a DEM on this device.
  const dem = await importFile(path.join(RASTERS, "synthetic_valley_dem.tif"));
  const slope = await job("Valley slope", { tool: "slope", input: ds(dem.id), options: { verticalUnits: "m" } });
  const acc = await job("Valley flow accumulation", { tool: "flowAccumulation", input: ds(dem.id), options: { verticalUnits: "m" } });
  record("terrain", { slope: slope.result?.digest, flowAccumulation: acc.result?.digest });

  // 6. A weather station history from a local NOAA GHCN-Daily file.
  const ghcn = await invoke<{ dataset: Ds; summary?: unknown }>("eo_ghcn", {
    projectId,
    body: { path: path.join(ROOT, "fixtures", "small", "observations", "ghcnd_NLM00006260_2025-06.csv"), station: { id: "NLM00006260", name: "De Bilt", lon: 5.1797, lat: 52.0989 } },
  });
  expect(ghcn.dataset.featureCount ?? 1).toBeGreaterThan(0);
  record("weather", { dataset: ghcn.dataset.name });

  // 7. Chart data from a layer (the same aggregate the dashboard draws and filters with).
  const agg = await invoke<{ rows: Array<{ key: unknown; value: number }> }>("carto_aggregate", {
    projectId,
    request: { source: { kind: "public", logicalId: "osm.buildings" }, type: "bar", field: "class", valueOp: "count", limit: 10 },
  });
  expect((agg.rows ?? []).length).toBeGreaterThan(1);
  record("chart", { bars: agg.rows.length });

  // 8. Edit a local vector: a working copy of a public layer, add a polygon, undo, redo.
  const wc = await invoke<{ dataset: Ds } | Ds>("ud_copy_public", { projectId, logicalId: "osm.water", name: "Water (walkthrough copy)" });
  const copy = ("dataset" in wc ? wc.dataset : wc) as Ds;
  const poly = { type: "Polygon", coordinates: [[[4.357, 52.011], [4.3575, 52.011], [4.3575, 52.0113], [4.357, 52.0113], [4.357, 52.011]]] };
  const e1 = await invoke<{ dataset: Ds }>("ud_edit", { projectId, id: copy.id, request: { baseRevision: copy.revision, op: "create", features: [{ geometry: poly, properties: { name: "Walkthrough pond" } }] } });
  const u = await invoke<{ dataset: Ds }>("ud_undo", { projectId, id: copy.id, baseRevision: e1.dataset.revision });
  const r2 = await invoke<{ dataset: Ds }>("ud_redo", { projectId, id: copy.id, baseRevision: u.dataset.revision });
  expect(r2.dataset.featureCount).toBe(e1.dataset.featureCount);
  record("edit", { dataset: copy.id, features: r2.dataset.featureCount, revision: r2.dataset.revision });

  // 9. Export the derived GeoTIFF and an attributed map (PDF).
  const tif = await invoke<{ path: string }>("ud_export", { projectId, id: ndvi.result?.outputs?.[0], format: "geotiff", crs: null, dir: null });
  expect(existsSync(tif.path)).toBe(true);
  const doc = (await invoke<{ document: Record<string, unknown> }>("open_project", { id: projectId })).document;
  const layout = {
    id: "walk", name: "Walkthrough", page: { preset: "A4", orientation: "landscape", widthMm: 297, heightMm: 210 },
    map: { center: [4.3571, 52.0116], scale: 5000, bearing: 0, margins: [20, 10, 15, 10] },
    elements: [
      { id: "t", type: "title", anchor: "topLeft", xMm: 10, yMm: 5, wMm: 200, hMm: 12, sizePt: 16, text: NAME },
      { id: "n", type: "northArrow", anchor: "topRight", xMm: 14, yMm: 22, wMm: 10, hMm: 16 },
      { id: "s", type: "scaleBar", anchor: "bottomLeft", xMm: 14, yMm: 18, wMm: 50, hMm: 8 },
      { id: "a", type: "attribution", anchor: "bottomLeft", xMm: 10, yMm: 4, wMm: 270, hMm: 8 },
    ],
  };
  const pdf = await invoke<{ path: string; bytes?: number }>("layout_export", {
    projectId, layoutId: "walk", request: { format: "pdf", dpi: 150, quality: null, transparent: false }, document: { ...doc, layouts: [layout] }, dir: null, basemap: null,
  });
  expect(existsSync(pdf.path)).toBe(true);
  record("exports", { geotiff: path.basename(tif.path), pdf: path.basename(pdf.path) });

  // 10. A tool pack and a region pack from local files; then work in the region offline.
  if (TOOL_PACK) {
    const t = await invoke<{ tool: { id: string; version: string } }>("tools_install", { path: TOOL_PACK, uploadId: null });
    record("toolPack", t.tool);
  }
  if (REGION_PACK) {
    const r = await invoke<{ projectId: string; manifest: { name: string } }>("pkg_import_file", { path: REGION_PACK, uploadId: null });
    const opened = await invoke<{ catalog: { region: { name: string; center: [number, number] } } }>("open_project", { id: r.projectId });
    const c = opened.catalog.region.center;
    const hits = await invoke<{ hits: Array<{ name: string }> }>("location_search", { body: { q: "Gare", near: c, limit: 5 } });
    const route = await invoke<{ distanceM: number; reachable: boolean }>("routing_route", { body: { stops: [{ lon: c[0], lat: c[1] }, { lon: c[0] + 0.01, lat: c[1] + 0.005 }], mode: "car" } });
    record("regionPack", { name: r.manifest.name, region: opened.catalog.region.name, searchHits: (hits.hits ?? []).length, firstHit: hits.hits?.[0]?.name, routeM: route.distanceM, reachable: route.reachable });
    expect(route.reachable).toBe(true);
    expect((hits.hits ?? []).length).toBeGreaterThan(0);
    // Back to the walkthrough project for the second session.
    await invoke("open_project", { id: projectId });
  }
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 20_000 });
  record("projectId", projectId);
  expect(requests.filter((u) => !LOCAL.test(u))).toEqual([]);
  await invoke("plugin:window|close", { label: "main" }).catch(() => undefined);
});

test("@walk2 reopen after a restart: layers, history and results are intact", async () => {
  test.setTimeout(10 * 60_000);
  projectId = String(facts.projectId ?? "");
  await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible({ timeout: 60_000 });
  await page.getByRole("button", { name: NAME, exact: true }).click();
  await waitMapIdle(page);
  const list = await invoke<Ds[]>("ud_list", { projectId });
  const names = list.map((d) => d.name);
  for (const want of ["September NDVI", "Valley slope", "Valley flow accumulation", "Water (walkthrough copy)"]) {
    expect(names.some((n) => n.startsWith(want)), `${want} in ${names.join(", ")}`).toBe(true);
  }
  const edit = facts.edit as { dataset: string; features: number };
  const hist = await invoke<{ entries?: unknown[] } | unknown[]>("ud_history", { projectId, id: edit.dataset });
  const entries = Array.isArray(hist) ? hist : (hist.entries ?? []);
  expect(entries.length).toBeGreaterThan(0);
  const copy = list.find((d) => d.id === edit.dataset);
  expect(copy?.featureCount).toBe(edit.features);
  const r = await invoke<{ distanceM: number }>("routing_route", { body: { stops: [{ lon: 4.3563, lat: 52.0067 }, { lon: 4.3579, lat: 52.0116 }], mode: "walk" } });
  expect(r.distanceM).toBeGreaterThan(300);
  record("reopen", { datasets: list.length, historyEntries: entries.length });
  expect(requests.filter((u) => !LOCAL.test(u))).toEqual([]);
  await invoke("plugin:window|close", { label: "main" }).catch(() => undefined);
});
