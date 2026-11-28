/**
 * Desktop (Tauri + WebView2), terrain gate, networking blocked: the same checks as the web spec on
 * this device. Driven by tests/gates/terrain/gate.py (SOLVOR_DESKTOP_CDP, SOLVOR_TERRAIN_* variables).
 */
import path from "node:path";
import { fileURLToPath } from "node:url";
import { type Browser, type Page, chromium, expect, test } from "@playwright/test";
import { waitMapIdle } from "./helpers";
import { type Adapter, type Job, analyses, record, scene3d } from "./terrain-shared";

const CDP = process.env.SOLVOR_DESKTOP_CDP ?? "http://127.0.0.1:9333";
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const RASTERS = path.join(ROOT, "fixtures", "small", "raster");
let browser: Browser;
let page: Page;
const requests: string[] = [];
let projectId = "";

test.beforeAll(async () => {
  browser = await chromium.connectOverCDP(CDP);
  page = browser.contexts()[0]?.pages().find((p) => !p.url().startsWith("devtools")) as Page;
  page.on("request", (r) => requests.push(r.url()));
  await page.waitForLoadState("domcontentloaded");
});

test.afterAll(async () => {
  await browser?.close();
});

type TauriWindow = { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> } };
const invoke = <T,>(cmd: string, args?: unknown) =>
  page.evaluate(
    ([c, a]) => (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke(c as string, a).catch((e: unknown) => {
      throw new Error(`${c}: ${typeof e === "object" ? JSON.stringify(e) : String(e)}`);
    }),
    [cmd, args] as const,
  ) as Promise<T>;

const adapter: Adapter = {
  datasets: () => invoke("ud_list", { projectId }),
  submit: async (name, spec) => (await invoke<{ jobs: Job[] }>("jobs_submit", { projectId, body: { name, steps: [{ spec: { ...spec, options: { ...((spec.options as object) ?? {}), outputName: name } } }] } })).jobs[0] as Job,
  get: (id) => invoke("jobs_get", { id }),
  value: (id, lon, lat) => invoke("eo_value", { projectId, id, lon, lat }),
  exportTif: async (id) => (await invoke<{ path: string }>("ud_export", { projectId, id, format: "geotiff", crs: null, dir: null })).path,
  profile: (body) => invoke("terrain_profile", { projectId, body }),
  memory: async () => (await invoke<{ total_private_bytes: number }>("sample_memory")).total_private_bytes ?? null,
};

const nav = (name: string) => page.getByRole("navigation", { name: "Workspace" }).getByRole("button", { name, exact: true }).click();

test("@offline DEMs, contours, profile, terrain analysis, hydrology and the 3D scene on this device", async () => {
  test.setTimeout(900_000);
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await page.getByLabel("Project name").fill("Terrain desktop");
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await waitMapIdle(page);
  projectId = (await invoke<Array<{ id: string; name: string }>>("list_projects")).find((p) => p.name === "Terrain desktop")?.id ?? "";
  expect(projectId).not.toBe("");
  const canary = await page.evaluate(() => fetch("https://example.com/", { cache: "no-store" }).then(() => "reached", () => "blocked"));
  expect(canary).toBe("blocked");
  // The canary was the only deliberate external request; everything after must be local.
  requests.splice(0);
  for (const f of [path.join(RASTERS, "dem_firenze_fiesole.tif"), path.join(RASTERS, "synthetic_valley_dem.tif"), process.env.SOLVOR_TERRAIN_PLANE ?? ""]) {
    const probe = await invoke<{ report: { rasters: Array<{ key: string }> } }>("ud_probe_paths", { paths: [f] });
    await invoke("ud_import", { projectId, options: { key: probe.report.rasters[0]?.key } });
  }
  // Contours: the same job as the web spec's Analyze panel run.
  const ds = await adapter.datasets();
  const fiesole = ds.find((d) => d.name.startsWith("dem_firenze_fiesole"));
  const r = await invoke<{ jobs: Job[] }>("jobs_submit", { projectId, body: { name: "Fiesole contours", steps: [{ spec: { tool: "contours", input: { kind: "dataset", id: fiesole?.id }, interval: 25, base: 0, options: { verticalUnits: "m", outputName: "Fiesole contours" } } }] } });
  let c = r.jobs[0] as Job;
  for (let i = 0; i < 240 && c.state !== "succeeded" && c.state !== "failed"; i++) {
    await page.waitForTimeout(500);
    c = await invoke<Job>("jobs_get", { id: c.id });
  }
  expect(c.state).toBe("succeeded");
  record("desktop", { contours: c.result?.stats, contourDigest: c.result?.digest });
  await analyses("desktop", adapter, page);
  // The profile panel works offline too.
  await nav("Terrain");
  await expect(page.getByTestId("terrain-panel").getByTestId("elevation-source").first()).toBeVisible({ timeout: 30_000 });
  await scene3d("desktop", adapter, page, nav, requests, /^(https?:\/\/(tauri|ipc|solvor)\.localhost|data:|blob:)/);
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await page.evaluate(() => (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke("plugin:window|close", { label: "main" })).catch(() => undefined);
});
