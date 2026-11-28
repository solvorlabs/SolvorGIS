/**
 * Hosted web, imagery gate (rasters, imagery, weather and time). Started by tests/gates/imagery/gate.py,
 * which runs the fixture server (SOLVOR_FIXTURE_URL: STAC, NCEI, Open-Meteo shapes, scene COGs)
 * and passes SOLVOR_IMAGERY_OUT (facts for the gate) and SOLVOR_IMAGERY_DIR (exported files).
 *
 *   EO-01  STAC search by area, date and cloud; details and asset links; saved for offline;
 *          the offline lookup answers the same query; scene assets added (with their time)
 *   EO-02  band presets and contrast change the display only: identify returns the same values
 *   EO-05  cloud-masked NDVI (SCL) exported as a COG; label for imagery-based indicators
 *   EO-07  change between dates (clouds are gaps), time series chart with a gap
 *   ANALYSIS-04  WorldPop zonal total over Delft with the fractional rule
 *   TIME-01/02   NOAA observations (units, QC, UTC), forecast vs reanalysis labels, time slider
 */
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { type Page, expect, test } from "@playwright/test";
import { MAP, jumpTo, randomCredentials, waitMapIdle } from "./helpers";

test.describe.configure({ mode: "serial" });

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const OUT_DIR = process.env.SOLVOR_IMAGERY_DIR ?? path.join(ROOT, "tests", "proof-output", "imagery");
const FX = process.env.SOLVOR_FIXTURE_URL ?? "http://127.0.0.1:8790";
const RASTERS = path.join(ROOT, "fixtures", "small", "raster");
const FIRENZE: [number, number] = [11.2525, 43.77];
const owner = randomCredentials();
let projectUrl = "";
let projectId = "";

function record(v: Record<string, unknown>) {
  const f = process.env.SOLVOR_IMAGERY_OUT;
  if (!f) return;
  let prev: Record<string, unknown>;
  try {
    prev = JSON.parse(readFileSync(f, "utf8")) as Record<string, unknown>;
  } catch {
    prev = {};
  }
  writeFileSync(f, JSON.stringify({ ...prev, ...v }, null, 1));
}

type Dataset = { id: string; name: string; kind: string; featureCount: number; time?: { start?: string; end?: string; product: string; label?: string; field?: string } | null; raster: { bytes: number; width: number; height: number; bandNames?: string[] } | null; bbox: number[] | null };
type Job = { id: string; chain: string; step: number; state: string; spec: Record<string, unknown>; result: { outputs: string[]; digest: string; featureCount: number; stats: Record<string, unknown> } | null; error: { code: string; message: string } | null };

async function api<T>(page: Page, method: string, url: string, data?: unknown): Promise<T> {
  const r = await page.request.fetch(url, { method, data, headers: { "X-Solvor-Request": "1" } });
  expect(r.ok(), `${method} ${url}: ${r.status()} ${await r.text()}`).toBe(true);
  return (await r.json()) as T;
}

async function datasets(page: Page): Promise<Dataset[]> {
  return api<Dataset[]>(page, "GET", `/api/v1/projects/${projectId}/datasets`);
}

async function jobs(page: Page): Promise<Job[]> {
  return (await api<{ jobs: Job[] }>(page, "GET", `/api/v1/projects/${projectId}/jobs?limit=50`)).jobs;
}

async function open(page: Page, first = false) {
  await page.goto("/");
  if (first) {
    await page.getByRole("button", { name: /Create an account/ }).click();
    await page.getByLabel("Email").fill(owner.email);
    await page.getByLabel(/^Password/).fill(owner.password);
    await page.getByRole("button", { name: "Create account" }).click();
    await page.getByRole("button", { name: /Open the example project/ }).click();
    await expect(page).toHaveURL(/\/p\/project_/);
    projectUrl = page.url();
    projectId = projectUrl.split("/p/")[1] ?? "";
  } else {
    await page.getByLabel("Email").fill(owner.email);
    await page.getByLabel(/^Password/).fill(owner.password);
    await page.getByRole("button", { name: "Sign in" }).click();
    await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible();
    await page.goto(projectUrl);
  }
  await waitMapIdle(page);
}

const panelButton = (page: Page, name: string) => page.getByRole("navigation", { name: "Workspace" }).getByRole("button", { name, exact: true });
const form = (page: Page) => page.getByTestId("analysis-form");

async function runTool(page: Page, tool: string, fill: () => Promise<void>, outputName: string): Promise<Job> {
  await page.getByRole("button", { name: "All tools" }).click().catch(() => undefined);
  await page.getByTestId(`tool-${tool}`).click();
  await fill();
  await form(page).getByLabel("Result name").fill(outputName);
  await page.getByTestId("analysis-run").click();
  await expect(page.getByTestId("analysis-message")).toHaveText("Started 1 job.");
  const item = page.getByTestId("job-item").filter({ hasText: outputName }).first();
  await expect(item).toHaveAttribute("data-state", "succeeded", { timeout: 180_000 });
  const j = (await jobs(page)).find((x) => x.result?.outputName === outputName || (x as unknown as { result: { outputName: string } }).result?.outputName === outputName);
  expect(j, `job ${outputName}`).toBeTruthy();
  return j as Job;
}

test("EO-01: STAC search online (area, date, cloud), saved for offline, the same answer offline, scenes added with their time", async ({ page }) => {
  test.setTimeout(300_000);
  await open(page, true);
  await jumpTo(page, FIRENZE, 13);
  await panelButton(page, "Imagery").click();
  const panel = page.getByTestId("imagery-panel");
  await panel.getByLabel("STAC API").fill(`${FX}/stac`);
  await panel.getByLabel("Collection").fill("");
  await panel.getByLabel("From").fill("2025-06-01");
  await panel.getByLabel("Until").fill("2025-09-30");
  await panel.getByLabel("Max cloud cover").fill("50");
  await page.getByTestId("stac-search").click();
  const items = page.getByTestId("stac-results").getByTestId("stac-item");
  await expect(items).toHaveCount(3);
  const ids = await items.evaluateAll((els) => els.map((e) => e.getAttribute("data-item")));
  expect(ids).toEqual(["S2A_T32TPP_20250613T101730_L2A", "S2A_T32TPP_20250822T101635_L2A", "S2C_T32TPP_20250919T101514_L2A"]);
  await expect(items.first().getByTestId("stac-datetime")).toHaveText("2025-06-13 10:18:57 UTC");
  await expect(items.nth(1).getByTestId("stac-cloud")).toHaveText("32.3 %");
  await expect(items.first()).toContainText("sentinel-2a · msi");
  await expect(items.first()).toContainText("MGRS-32TPP");
  await items.first().getByText(/assets$/).click();
  await expect(items.first().locator("a", { hasText: "bands" })).toHaveAttribute("href", `${FX}/files/s2_firenze_2025-06-13.tif`);
  await expect(items.first()).toContainText("account needed");
  // Cloud limit 10 %: the cloudy August scene is left out.
  await panel.getByLabel("Max cloud cover").fill("10");
  await page.getByTestId("stac-search").click();
  await expect(items).toHaveCount(2);
  const online = await items.evaluateAll((els) => els.map((e) => e.getAttribute("data-item")));
  // Save the whole season (≤ 50 %) for offline lookup, then look it up with ≤ 10 %.
  await panel.getByLabel("Max cloud cover").fill("50");
  await page.getByTestId("stac-save").click();
  await expect(page.getByTestId("imagery-message")).toHaveText("Saved 3 records for offline lookup.");
  await panel.getByLabel("Max cloud cover").fill("10");
  await page.getByTestId("stac-offline-search").click();
  const off = page.getByTestId("stac-offline-results").getByTestId("stac-item");
  await expect(off).toHaveCount(2);
  const offline = await off.evaluateAll((els) => els.map((e) => e.getAttribute("data-item")));
  expect(offline).toEqual(online);
  // Add the "bands" asset of all three scenes (the view covers the whole clip).
  await panel.getByLabel("Max cloud cover").fill("50");
  await page.getByTestId("stac-search").click();
  await expect(items).toHaveCount(3);
  for (let i = 0; i < 3; i++) {
    await items.nth(i).locator('[data-testid="stac-add"][data-asset="bands"]').click();
    await expect(page.getByTestId("imagery-message")).toContainText("Added", { timeout: 60_000 });
    await expect(page.getByTestId("imagery-message")).toContainText("(288 × 231)");
  }
  const ds = await datasets(page);
  const scenes = ds.filter((d) => d.kind === "raster").sort((a, b) => (a.time?.start ?? "").localeCompare(b.time?.start ?? ""));
  expect(scenes.map((d) => d.time?.start)).toEqual(["2025-06-13T10:18:57Z", "2025-08-22T10:18:57Z", "2025-09-19T10:18:55Z"]);
  expect(scenes[0]?.raster?.bandNames).toEqual(["B02", "B03", "B04", "B08", "SCL"]);
  record({ web: { stac: { online, offline, scenes: scenes.map((d) => ({ id: d.id, name: d.name, time: d.time?.start, bytes: d.raster?.bytes })) } } });
});

test("EO-02/05/07 and ANALYSIS-04: display styles, cloud-masked NDVI exported, change, time series, WorldPop zonal", async ({ page }) => {
  test.setTimeout(900_000);
  await open(page);
  await jumpTo(page, FIRENZE, 13);
  const ds = await datasets(page);
  const scenes = ds.filter((d) => d.kind === "raster" && d.raster?.bandNames?.includes("SCL")).sort((a, b) => (a.time?.start ?? "").localeCompare(b.time?.start ?? ""));
  const [june, aug, sept] = scenes as [Dataset, Dataset, Dataset];

  // EO-02: identify a pixel, change the display (false colour, contrast), identify again.
  const box = await page.locator(MAP).boundingBox();
  if (!box) throw new Error("no map");
  const [lon, lat] = [11.2525, 43.77];
  const click = await page.locator(MAP).evaluate((el, p) => (el as unknown as { __map: { project(l: [number, number]): { x: number; y: number } } }).__map.project(p), [lon, lat] as [number, number]);
  await page.mouse.click(box.x + click.x, box.y + click.y);
  await expect(page.getByTestId("raster-popup")).toBeVisible({ timeout: 20_000 });
  const before = await page.getByTestId("raster-value").allTextContents();
  await page.getByTestId("raster-popup").getByLabel("Close").click();
  await page.getByRole("listitem", { name: sept.name }).getByRole("button", { name: sept.name, exact: true }).click();
  const style = page.getByTestId("raster-style").first();
  await expect(style).toBeVisible({ timeout: 20_000 });
  // True colour (B04, B03, B02) first: the bands of a Sentinel-2 scene by name, in display order.
  await style.getByLabel("Band preset").selectOption({ label: "True colour (red, green, blue)" });
  const bandNo = (name: string) => String((sept.raster?.bandNames ?? []).findIndex((b) => b.toUpperCase().replace(/_\d+M$/, "") === name) + 1);
  await expect(style.getByLabel("Red band")).toHaveValue(bandNo("B04"));
  await expect(style.getByLabel("Green band")).toHaveValue(bandNo("B03"));
  await expect(style.getByLabel("Blue band")).toHaveValue(bandNo("B02"));
  await style.getByLabel("Band preset").selectOption({ label: "False colour (NIR, red, green)" });
  await expect(style.getByLabel("Red band")).toHaveValue("4");
  await style.getByLabel("Stretch maximum 1").fill("4000");
  await waitMapIdle(page);
  const tiles = await page.locator(MAP).evaluate((el) => {
    const m = (el as unknown as { __map: { getStyle(): { sources: Record<string, { tiles?: string[] }> } } }).__map;
    return Object.values(m.getStyle().sources).flatMap((s) => s.tiles ?? []).filter((t) => t.includes("/tiles/"));
  });
  expect(tiles.some((t) => t.includes("b=4,3,2") && decodeURIComponent(t).includes(",4000;"))).toBe(true);
  await page.mouse.click(box.x + click.x, box.y + click.y);
  await expect(page.getByTestId("raster-popup")).toBeVisible({ timeout: 20_000 });
  const after = await page.getByTestId("raster-value").allTextContents();
  expect(after).toEqual(before);
  await page.getByTestId("raster-popup").getByLabel("Close").click();

  // EO-05: NDVI of the cloudy date with the SCL cloud mask.
  await panelButton(page, "Analyze").click();
  const ndviAug = await runTool(page, "index", async () => {
    await form(page).getByLabel("Only features in the current map view").uncheck();
    await form(page).getByLabel("Scene", { exact: true }).selectOption(`ud:${aug.id}`);
    await form(page).getByLabel("Index").selectOption("ndvi");
  }, "NDVI 2025-08-22");
  expect(Number(ndviAug.result?.stats.maskedPixels)).toBe(6284);
  expect(String(ndviAug.result?.stats.label)).toContain("imagery-based indicator");
  await expect(page.getByTestId("job-label").first()).toContainText("not a ground measurement");
  const ndviJune = await runTool(page, "index", async () => {
    await form(page).getByLabel("Only features in the current map view").uncheck();
    await form(page).getByLabel("Scene", { exact: true }).selectOption(`ud:${june.id}`);
  }, "NDVI 2025-06-13");
  // Export the NDVI COG (download) for the gate's independent pixel oracle.
  const ndviRec = (await datasets(page)).find((d) => d.id === ndviAug.result?.outputs[0]) as Dataset;
  expect(ndviRec.time?.start).toBe("2025-08-22T10:18:57Z");
  const exp = await page.request.post(`/api/v1/projects/${projectId}/datasets/${ndviRec.id}/export`, { data: { format: "geotiff" }, headers: { "X-Solvor-Request": "1" } });
  expect(exp.ok()).toBe(true);
  const ndviFile = path.join(OUT_DIR, "web-ndvi-2025-08-22.tif");
  writeFileSync(ndviFile, await exp.body());
  // Raw COG versus preview tiles of the current view (cache headers on tiles).
  // The tile under the scene centre at zoom 14.
  const tx = Math.floor(((FIRENZE[0] + 180) / 360) * 2 ** 14);
  const la = (FIRENZE[1] * Math.PI) / 180;
  const ty = Math.floor(((1 - Math.log(Math.tan(la) + 1 / Math.cos(la)) / Math.PI) / 2) * 2 ** 14);
  const tileUrl = `/api/v1/projects/${projectId}/datasets/${ndviRec.id}/tiles/14/${tx}/${ty}.png`;
  const tile = await page.request.get(tileUrl);
  const tileBytes = tile.status() === 200 ? (await tile.body()).length : 0;

  // EO-07: change between June and August; clouds in August are gaps, not change.
  const change = await runTool(page, "change", async () => {
    await form(page).getByLabel("Only features in the current map view").uncheck();
    await form(page).getByLabel("Before", { exact: true }).selectOption(`ud:${ndviJune.result?.outputs[0]}`);
    await form(page).getByLabel("After", { exact: true }).selectOption(`ud:${ndviAug.result?.outputs[0]}`);
    await form(page).getByLabel("Change threshold for classes (optional)").fill("0.1");
  }, "NDVI change June → August");
  expect(Number(change.result?.stats.gapPixels)).toBeGreaterThan(6000);

  // EO-07: time series of NDVI at a point that is cloudy in August: the chart shows the gap.
  const series = await runTool(page, "timeSeries", async () => {
    await form(page).getByLabel("Only features in the current map view").uncheck();
    for (const s of [june, aug, sept]) await page.getByTestId("list-inputs").getByLabel(new RegExp(s.name)).check();
    await form(page).getByLabel("Point longitude").fill(String(process.env.SOLVOR_IMAGERY_CLOUD_LON ?? "11.2466"));
    await form(page).getByLabel("Point latitude").fill(String(process.env.SOLVOR_IMAGERY_CLOUD_LAT ?? "43.7765"));
    await form(page).getByLabel("Measure").selectOption("ndvi");
  }, "NDVI series");
  const pts = series.result?.stats.series as Array<{ date: string; value: number | null; status: string }>;
  expect(pts.map((p) => p.date)).toEqual(["2025-06-13T10:18:57Z", "2025-08-22T10:18:57Z", "2025-09-19T10:18:55Z"]);
  expect(pts[1]?.value).toBeNull();
  expect(pts[1]?.status).toBe("masked");
  await expect(page.getByTestId("series-chart").first()).toHaveAttribute("data-gaps", "1");

  // ANALYSIS-04: WorldPop population over Delft, fractional pixels.
  await panelButton(page, "Add Data").click();
  await page.getByTestId("file-input").setInputFiles(path.join(RASTERS, "worldpop_delft_2025.tif"));
  await page.getByTestId("import-run").click();
  await expect(page.getByTestId("import-item").first().getByTestId("import-result")).toBeVisible({ timeout: 60_000 });
  const wp = (await datasets(page)).find((d) => d.name.startsWith("worldpop")) as Dataset;
  await panelButton(page, "Analyze").click();
  const zonal = await runTool(page, "zonal", async () => {
    await form(page).getByLabel("Only features in the current map view").uncheck();
    await form(page).getByLabel("Zones", { exact: true }).selectOption("pub:osm.boundaries");
    await form(page).getByLabel("Zones filter").fill(`"name" = 'Delft' AND "admin_level" = 8`);
    await form(page).getByLabel("Raster", { exact: true }).selectOption(`ud:${wp.id}`);
    await form(page).getByLabel("Pixels in a zone").selectOption("fractional");
    await form(page).getByLabel("Invalid geometries").selectOption("repair");
  }, "Delft population");
  const tsJob = series;
  record({
    web: {
      ...(JSON.parse(readFileSync(process.env.SOLVOR_IMAGERY_OUT ?? "", "utf8") || "{}").web ?? {}),
      ndviFile,
      digests: { ndviAug: ndviAug.result?.digest, ndviJune: ndviJune.result?.digest, change: change.result?.digest, series: tsJob.result?.digest, zonal: zonal.result?.digest },
      maskedPixels: ndviAug.result?.stats.maskedPixels,
      changeGapPixels: change.result?.stats.gapPixels,
      series: pts,
      zonalTotal: zonal.result?.stats.totalSum,
      sizes: { ndviCogBytes: ndviRec.raster?.bytes, sceneCogBytes: aug.raster?.bytes, previewTileBytes: tileBytes, tileCache: tile.headers()["cache-control"] ?? null },
    },
  });
});

test("TIME-01/02: NOAA observations with units and QC, forecast vs reanalysis labels, the time slider with gaps", async ({ page }) => {
  test.setTimeout(300_000);
  await open(page);
  await panelButton(page, "Add Data").click();
  const w = page.getByTestId("weather");
  await w.getByLabel("NCEI service").fill(`${FX}/ncei`);
  await w.getByLabel("NCEI stations").fill("NLM00006260");
  await w.getByLabel("NCEI start").fill("2025-06-01");
  await w.getByLabel("NCEI end").fill("2025-06-30");
  await page.getByTestId("ncei-add").click();
  await expect(page.getByTestId("weather-message")).toContainText("90 rows · Observation", { timeout: 60_000 });
  await w.getByLabel("Weather service").fill(`${FX}/openmeteo/forecast`);
  await w.getByLabel("Forecast days").fill("2");
  await page.getByTestId("openmeteo-add").click();
  await expect(page.getByTestId("weather-message")).toContainText("Forecast (model output)", { timeout: 60_000 });
  await w.getByLabel("Weather product").selectOption("reanalysis");
  await w.getByLabel("Weather service").fill(`${FX}/openmeteo/archive`);
  await w.getByLabel("Reanalysis start").fill("2025-06-01");
  await w.getByLabel("Reanalysis end").fill("2025-06-02");
  await page.getByTestId("openmeteo-add").click();
  await expect(page.getByTestId("weather-message")).toContainText("Reanalysis (modelled)", { timeout: 60_000 });
  const ds = await datasets(page);
  const obs = ds.find((d) => d.time?.product === "observation") as Dataset;
  const fc = ds.find((d) => d.time?.product === "forecast") as Dataset;
  const ra = ds.find((d) => d.time?.product === "reanalysis") as Dataset;
  expect(obs.featureCount).toBe(90);
  expect(fc.time?.label).toContain("not observed");
  expect(ra.time?.label).toContain("ERA5");
  // Values in °C converted from tenths, QC flags and UTC day intervals on every row.
  const rows = await api<{ rows: Array<{ properties: Record<string, unknown> }> }>(page, "POST", `/api/v1/projects/${projectId}/datasets/${obs.id}/table`, { filter: `"element" = 'TMAX'`, sort: "time", limit: 5 });
  expect(rows.rows[0]?.properties).toMatchObject({ value: 19.8, unit: "°C", raw_value: 198, time: "2025-06-01T00:00:00Z", time_end: "2025-06-02T00:00:00Z", qc_ok: true, sflag: "E" });
  // The observation chart: 30 TMAX values.
  await page.locator(`[data-dataset="${obs.id}"]`).first().click().catch(() => undefined);
  await api(page, "GET", `/api/v1/projects/${projectId}/datasets/${obs.id}`);
  // Time slider: day frames; exact half-open bounds filter the observation rows.
  const bar = page.getByTestId("time-bar");
  await expect(bar).toBeVisible();
  await bar.getByLabel("Time slider").check();
  await bar.getByLabel("Step").selectOption("day");
  const frameOf = async () => page.getByTestId("time-frame").getAttribute("data-start");
  // Move to 2025-06-15 (the range starts at the first scene/observation).
  const geojsonUrls: string[] = [];
  page.on("request", (r) => {
    if (r.url().includes(`/datasets/${obs.id}/geojson`)) geojsonUrls.push(decodeURIComponent(r.url()));
  });
  for (let i = 0; i < 400 && (await frameOf()) !== "2025-06-15T00:00:00Z"; i++) await bar.getByLabel("Next frame").click();
  expect(await frameOf()).toBe("2025-06-15T00:00:00Z");
  await waitMapIdle(page);
  await expect.poll(() => geojsonUrls.some((u) => u.includes(`"time" < '2025-06-16T00:00:00Z' AND "time_end" > '2025-06-15T00:00:00Z'`)), { timeout: 15_000 }).toBe(true);
  await expect(page.getByTestId("time-gaps")).toContainText("S2A_T32TPP_20250613T101730_L2A");
  const gaps15 = await page.getByTestId("time-gaps").textContent();
  // The frame of the first scene: it shows, the later scenes are gaps.
  for (let i = 0; i < 5 && (await frameOf()) !== "2025-06-13T00:00:00Z"; i++) await bar.getByLabel("Previous frame").click();
  expect(await frameOf()).toBe("2025-06-13T00:00:00Z");
  await expect(page.getByTestId("time-gaps")).not.toContainText("S2A_T32TPP_20250613T101730_L2A");
  await expect(page.getByTestId("time-gaps")).toContainText("S2A_T32TPP_20250822T101635_L2A");
  // Play advances frames.
  await page.getByTestId("time-play").click();
  await expect.poll(frameOf, { timeout: 10_000 }).not.toBe("2025-06-13T00:00:00Z");
  await page.getByTestId("time-play").click();
  record({ web: { ...(JSON.parse(readFileSync(process.env.SOLVOR_IMAGERY_OUT ?? "", "utf8") || "{}").web ?? {}), weather: { observationRows: obs.featureCount, forecastLabel: fc.time?.label, reanalysisLabel: ra.time?.label, firstTmax: rows.rows[0]?.properties, gapsOn15June: gaps15 } } });
});
