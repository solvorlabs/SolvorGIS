/**
 * Hosted web, terrain gate (terrain, water and 3D). Started by tests/gates/terrain/gate.py with
 * SOLVOR_TERRAIN_OUT (facts), SOLVOR_TERRAIN_DIR (exports), SOLVOR_TERRAIN_PLANE (an analytic plane DEM),
 * SOLVOR_TERRAIN_PLANE_LONLAT, SOLVOR_TERRAIN_OUTLET and SOLVOR_TERRAIN_BUILDINGS.
 */
import { writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { type Page, expect, test } from "@playwright/test";
import { MAP, jumpTo, randomCredentials, waitMapIdle } from "./helpers";
import { type Adapter, type Job, analyses, record, scene3d } from "./terrain-shared";

test.describe.configure({ mode: "serial" });

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const OUT_DIR = process.env.SOLVOR_TERRAIN_DIR ?? path.join(ROOT, "tests", "proof-output", "terrain");
const RASTERS = path.join(ROOT, "fixtures", "small", "raster");
const owner = randomCredentials();
let projectUrl = "";
let projectId = "";

async function call<T>(page: Page, method: string, url: string, data?: unknown): Promise<T> {
  const r = await page.request.fetch(url, { method, data, headers: { "X-Solvor-Request": "1" } });
  expect(r.ok(), `${method} ${url}: ${r.status()} ${await r.text()}`).toBe(true);
  return (await r.json()) as T;
}

function adapter(page: Page): Adapter {
  const P = `/api/v1/projects/${projectId}`;
  return {
    datasets: () => call(page, "GET", `${P}/datasets`),
    submit: async (name, spec) => (await call<{ jobs: Job[] }>(page, "POST", `${P}/jobs`, { name, steps: [{ spec: { ...spec, options: { ...((spec.options as object) ?? {}), outputName: name } } }] })).jobs[0] as Job,
    get: (id) => call(page, "GET", `/api/v1/jobs/${id}`),
    value: (id, lon, lat) => call(page, "GET", `${P}/datasets/${id}/value?lon=${lon}&lat=${lat}`),
    async exportTif(id, name) {
      const r = await page.request.post(`${P}/datasets/${id}/export`, { data: { format: "geotiff" }, headers: { "X-Solvor-Request": "1" } });
      expect(r.ok()).toBe(true);
      const f = path.join(OUT_DIR, name);
      writeFileSync(f, await r.body());
      return f;
    },
    profile: (req) => call(page, "POST", `${P}/elevation/profile`, req),
    memory: () => page.evaluate(() => (performance as unknown as { memory?: { usedJSHeapSize: number } }).memory?.usedJSHeapSize ?? null),
  };
}

const nav = (page: Page) => (name: string) => page.getByRole("navigation", { name: "Workspace" }).getByRole("button", { name, exact: true }).click();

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

test("TERRAIN-01: DEMs imported, elevation sources documented, a drawn profile, contours from the Analyze panel", async ({ page }) => {
  test.setTimeout(600_000);
  await open(page, true);
  await nav(page)("Add Data");
  await page.getByTestId("file-input").setInputFiles([path.join(RASTERS, "dem_firenze_fiesole.tif"), path.join(RASTERS, "synthetic_valley_dem.tif"), process.env.SOLVOR_TERRAIN_PLANE ?? ""]);
  await page.getByTestId("import-run").click();
  await expect(page.getByTestId("import-item").getByTestId("import-result")).toHaveCount(3, { timeout: 120_000 });
  // Elevation sources: the data set DEM (units and datum documented) and the imported ones.
  await nav(page)("Terrain");
  const panel = page.getByTestId("terrain-panel");
  const pub = panel.locator('[data-source="public:copernicus.elevation"]');
  await expect(pub.getByTestId("elevation-units")).toHaveText("metres, EGM2008");
  await expect(pub).toContainText("1 arc-second");
  const fiesole = panel.getByTestId("elevation-source").filter({ hasText: "dem_firenze_fiesole" });
  await expect(fiesole.getByTestId("elevation-units")).toContainText("units not recorded");
  // Draw a line across Fiesole and profile it.
  await jumpTo(page, [11.3, 43.81], 12);
  await panel.getByLabel("Profile source").selectOption({ label: "dem_firenze_fiesole" });
  await panel.getByLabel("Sampling interval").fill("30");
  await page.getByTestId("profile-draw").click();
  const box = await page.locator(MAP).boundingBox();
  for (const p of [[11.262, 43.792], [11.335, 43.828]] as Array<[number, number]>) {
    const xy = await page.locator(MAP).evaluate((el, q) => (el as unknown as { __map: { project(l: [number, number]): { x: number; y: number } } }).__map.project(q), p);
    await page.mouse.click((box?.x ?? 0) + xy.x, (box?.y ?? 0) + xy.y);
  }
  await expect(page.getByTestId("profile-draw")).toHaveText("Finish line (2 points)");
  await page.getByTestId("profile-draw").click();
  await page.getByTestId("profile-run").click();
  await expect(page.getByTestId("profile-chart")).toBeVisible({ timeout: 30_000 });
  expect(Number(await page.getByTestId("profile-chart").getAttribute("data-samples"))).toBeGreaterThan(100);
  // Contours at 25 m from the Analyze panel (the vertical units are chosen explicitly).
  await nav(page)("Analyze");
  await page.getByTestId("tool-contours").click();
  const form = page.getByTestId("analysis-form");
  await form.getByLabel("Only features in the current map view").uncheck();
  await form.getByLabel("DEM", { exact: true }).selectOption({ label: "dem_firenze_fiesole" });
  await form.getByLabel("Interval").fill("25");
  await form.getByLabel("DEM vertical units (if not recorded)").selectOption("m");
  await form.getByLabel("Result name").fill("Fiesole contours");
  await page.getByTestId("analysis-run").click();
  const item = page.getByTestId("job-item").filter({ hasText: "Fiesole contours" }).first();
  await expect(item).toHaveAttribute("data-state", "succeeded", { timeout: 120_000 });
  const jobs = (await call<{ jobs: Job[] }>(page, "GET", `/api/v1/projects/${projectId}/jobs?limit=20`)).jobs;
  const c = jobs.find((j) => j.result && (j.result as unknown as { outputName: string }).outputName === "Fiesole contours") as Job;
  record("web", { contours: c.result?.stats, contourDigest: c.result?.digest });
});

test("TERRAIN-02/03: hillshade and slope against oracles, drainage of the synthetic valley, spill to disk", async ({ page }) => {
  test.setTimeout(600_000);
  await open(page);
  await analyses("web", adapter(page), page);
});

test("TERRAIN-04: 3D terrain and buildings from local resources, orbit frame times, resources dropped on leaving", async ({ page }) => {
  test.setTimeout(300_000);
  const requests: string[] = [];
  page.on("request", (r) => requests.push(r.url()));
  await open(page);
  const origin = new URL(page.url()).origin.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  await scene3d("web", adapter(page), page, nav(page), requests, new RegExp(`^(${origin}|data:|blob:)`));
});
