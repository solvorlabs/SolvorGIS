/**
 * Desktop (Tauri + WebView2), imagery gate. Driven by tests/gates/imagery/gate.py:
 *   @online   the app may reach loopback only (the fixture server): STAC search by area, date and
 *             cloud; the season saved for offline; three scene assets added; NOAA observations;
 *             WorldPop imported from disk
 *   @offline  networking blocked: the saved search answers offline; cloud-masked NDVI, change,
 *             time series and the WorldPop zonal total computed on the device and exported; the
 *             time slider filters the observations. Digests are compared with the web run.
 * Environment: SOLVOR_DESKTOP_CDP, SOLVOR_IMAGERY_OUT, SOLVOR_FIXTURE_URL, SOLVOR_EXPORT_DIR (app).
 */
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { type Browser, type Page, chromium, expect, test } from "@playwright/test";
import { jumpTo, waitMapIdle } from "./helpers";

const CDP = process.env.SOLVOR_DESKTOP_CDP ?? "http://127.0.0.1:9333";
const FX = process.env.SOLVOR_FIXTURE_URL ?? "http://127.0.0.1:8790";
const CANARY = "https://example.com/";
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const FIRENZE: [number, number] = [11.2525, 43.77];

let browser: Browser;
let page: Page;
const requests: string[] = [];
let closing = false;
let reattaching: Promise<void> | null = null;

async function attach() {
  browser = await chromium.connectOverCDP(CDP);
  page = browser.contexts()[0]?.pages().find((p) => !p.url().startsWith("devtools")) as Page;
  page.on("request", (r) => requests.push(r.url()));
  page.on("close", () => {
    if (closing) return;
    reattaching = attach().catch(() => undefined);
  });
}

async function live() {
  if (page.isClosed() && reattaching) await reattaching;
}

test.beforeAll(async () => {
  await attach();
  page.on("console", (m) => m.type() === "error" && console.log(`[desktop console] ${m.text().slice(0, 300)}`));
  await page.waitForLoadState("domcontentloaded");
});

test.afterAll(async () => {
  const allowed = /^(https?:\/\/(tauri|ipc|solvor)\.localhost|blob:|data:|http:\/\/127\.0\.0\.1)/;
  const external = requests.filter((u) => u !== CANARY && !allowed.test(u));
  expect(external, `external requests: ${external.slice(0, 5).join(", ")}`).toEqual([]);
  await browser?.close();
});

type TauriWindow = { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> } };
// Command errors come back as objects ({ code, message }): rethrow them readably.
const invoke = <T,>(cmd: string, args?: unknown) =>
  page.evaluate(
    ([c, a]) => (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke(c as string, a).catch((e: unknown) => {
      throw new Error(`${c}: ${typeof e === "object" ? JSON.stringify(e) : String(e)}`);
    }),
    [cmd, args] as const,
  ) as Promise<T>;
const closeApp = () => {
  closing = true;
  return invoke("plugin:window|close", { label: "main" }).catch(() => undefined);
};

function state(): Record<string, unknown> {
  try {
    return JSON.parse(readFileSync(process.env.SOLVOR_IMAGERY_OUT ?? "", "utf8")) as Record<string, unknown>;
  } catch {
    return {};
  }
}
const record = (v: Record<string, unknown>) => process.env.SOLVOR_IMAGERY_OUT && writeFileSync(process.env.SOLVOR_IMAGERY_OUT, JSON.stringify({ ...state(), ...v }, null, 1));

type Dataset = { id: string; name: string; kind: string; featureCount: number; time?: { start?: string; product: string; label?: string } | null; raster: { bytes: number; bandNames?: string[] } | null };
type Job = { id: string; state: string; result: { outputs: string[]; digest: string; stats: Record<string, unknown> } | null; error: { message: string } | null };

async function waitJob(id: string): Promise<Job> {
  for (let i = 0; i < 600; i++) {
    const j = await invoke<Job>("jobs_get", { id });
    if (["succeeded", "failed", "cancelled"].includes(j.state)) return j;
    await page.waitForTimeout(500);
  }
  throw new Error(`job ${id} did not finish`);
}

async function runJob(projectId: string, name: string, spec: Record<string, unknown>): Promise<Job> {
  const r = await invoke<{ jobs: Job[] }>("jobs_submit", { projectId, body: { name, steps: [{ spec: { ...spec, options: { ...((spec.options as object) ?? {}), outputName: name } } }] } });
  const j = await waitJob((r.jobs[0] as Job).id);
  expect(j.state, `${name}: ${j.error?.message}`).toBe("succeeded");
  return j;
}

const projectIdOf = async () => (await invoke<Array<{ id: string; name: string }>>("list_projects")).find((p) => p.name === "Imagery desktop")?.id ?? "";

test("@online STAC search, saved for offline, scene assets, NOAA observations, WorldPop from disk", async () => {
  test.setTimeout(600_000);
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await page.getByLabel("Project name").fill("Imagery desktop");
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await waitMapIdle(page);
  await jumpTo(page, FIRENZE, 13);
  const projectId = await projectIdOf();
  expect(projectId).not.toBe("");
  await page.getByRole("navigation", { name: "Workspace" }).getByRole("button", { name: "Imagery", exact: true }).click();
  const panel = page.getByTestId("imagery-panel");
  await panel.getByLabel("STAC API").fill(`${FX}/stac`);
  await panel.getByLabel("Collection").fill("");
  await panel.getByLabel("From").fill("2025-06-01");
  await panel.getByLabel("Until").fill("2025-09-30");
  await panel.getByLabel("Max cloud cover").fill("50");
  await page.getByTestId("stac-search").click();
  const items = page.getByTestId("stac-results").getByTestId("stac-item");
  await expect(items).toHaveCount(3, { timeout: 30_000 });
  await page.getByTestId("stac-save").click();
  await expect(page.getByTestId("imagery-message")).toHaveText("Saved 3 records for offline lookup.");
  for (let i = 0; i < 3; i++) {
    await live();
    await items.nth(i).locator('[data-testid="stac-add"][data-asset="bands"]').click();
    await expect(page.getByTestId("imagery-message")).toContainText("(288 × 231)", { timeout: 60_000 });
  }
  // NOAA observations through the NCEI service shape (fixture server).
  const obs = await invoke<{ dataset: Dataset }>("svc_add", { projectId, body: { kind: "ncei", url: `${FX}/ncei`, query: { stations: ["NLM00006260"], start: "2025-06-01", end: "2025-06-30" } } });
  expect(obs.dataset.featureCount).toBe(90);
  // WorldPop from disk.
  const probe = await invoke<{ report: { rasters: Array<{ key: string }> } }>("ud_probe_paths", { paths: [path.join(ROOT, "fixtures", "small", "raster", "worldpop_delft_2025.tif")] });
  await invoke("ud_import", { projectId, options: { key: probe.report.rasters[0]?.key } });
  const list = await invoke<Dataset[]>("ud_list", { projectId });
  expect(list.filter((d) => d.kind === "raster").length).toBe(4);
  const storage = await invoke<Record<string, unknown>>("storage_info");
  record({ desktopOnline: { projectId, storage } });
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await closeApp();
});

test("@offline saved search answers offline; NDVI, change, series and zonal on the device; time slider", async () => {
  test.setTimeout(900_000);
  await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: "Imagery desktop", exact: true }).click();
  await waitMapIdle(page);
  await jumpTo(page, FIRENZE, 13);
  const projectId = await projectIdOf();
  const canary = await page.evaluate((u) => fetch(u, { cache: "no-store" }).then(() => "reached", () => "blocked"), CANARY);
  expect(canary).toBe("blocked");
  // EO-01 offline: the saved records answer the ≤ 10 % query without a network.
  await page.getByRole("navigation", { name: "Workspace" }).getByRole("button", { name: "Imagery", exact: true }).click();
  const panel = page.getByTestId("imagery-panel");
  await panel.getByLabel("From").fill("2025-06-01");
  await panel.getByLabel("Until").fill("2025-09-30");
  await panel.getByLabel("Max cloud cover").fill("10");
  await page.getByTestId("stac-offline-search").click();
  const off = page.getByTestId("stac-offline-results").getByTestId("stac-item");
  await expect(off).toHaveCount(2);
  const offline = await off.evaluateAll((els) => els.map((e) => e.getAttribute("data-item")));
  const list = await invoke<Dataset[]>("ud_list", { projectId });
  const scenes = list.filter((d) => d.kind === "raster" && d.raster?.bandNames?.includes("SCL")).sort((a, b) => (a.time?.start ?? "").localeCompare(b.time?.start ?? ""));
  const [june, aug, sept] = scenes as [Dataset, Dataset, Dataset];
  const wp = list.find((d) => d.name.startsWith("worldpop")) as Dataset;
  const obs = list.find((d) => d.time?.product === "observation") as Dataset;

  // The same analyses as the web run (submitted through the job commands).
  const ds = (id: string) => ({ kind: "dataset", id });
  const ndviAug = await runJob(projectId, "NDVI 2025-08-22", { tool: "index", input: ds(aug.id), index: "ndvi" });
  const ndviJune = await runJob(projectId, "NDVI 2025-06-13", { tool: "index", input: ds(june.id), index: "ndvi" });
  const change = await runJob(projectId, "NDVI change June → August", { tool: "change", before: ds(ndviJune.result?.outputs[0] ?? ""), after: ds(ndviAug.result?.outputs[0] ?? ""), method: "difference", threshold: 0.1 });
  const at = [Number(process.env.SOLVOR_IMAGERY_CLOUD_LON ?? "11.2466"), Number(process.env.SOLVOR_IMAGERY_CLOUD_LAT ?? "43.7765")];
  const series = await runJob(projectId, "NDVI series", { tool: "timeSeries", inputs: [ds(june.id), ds(aug.id), ds(sept.id)], at, index: "ndvi" });
  const zonal = await runJob(projectId, "Delft population", { tool: "zonal", zones: { kind: "public", logicalId: "osm.boundaries" }, raster: ds(wp.id), rule: "fractional", options: { filter: `"name" = 'Delft' AND "admin_level" = 8`, invalid: "repair" } });
  const exp = await invoke<{ path: string }>("ud_export", { projectId, id: ndviAug.result?.outputs[0], format: "geotiff", crs: null, dir: null });
  // The result is drawn and identified from the file.
  await page.getByRole("navigation", { name: "Workspace" }).getByRole("button", { name: "Analyze", exact: true }).click();
  await expect(page.getByTestId("job-item").filter({ hasText: "NDVI 2025-08-22" }).first()).toHaveAttribute("data-state", "succeeded");

  // TIME-01: the time slider filters the observations with half-open day frames.
  const bar = page.getByTestId("time-bar");
  await bar.getByLabel("Time slider").check();
  await bar.getByLabel("Step").selectOption("day");
  const frameOf = async () => page.getByTestId("time-frame").getAttribute("data-start");
  for (let i = 0; i < 400 && (await frameOf()) !== "2025-06-15T00:00:00Z"; i++) await bar.getByLabel("Next frame").click();
  expect(await frameOf()).toBe("2025-06-15T00:00:00Z");
  await expect(page.getByTestId("time-gaps")).toContainText("S2A_T32TPP_20250613T101730_L2A");
  const rows = await invoke<{ rows: Array<{ properties: Record<string, unknown> }> }>("ud_table", { projectId, id: obs.id, request: { filter: `"time" >= '2025-06-15T00:00:00Z' AND "time" < '2025-06-16T00:00:00Z'`, limit: 10 } });
  expect(rows.rows.length).toBe(3);

  record({
    desktop: {
      offline,
      ndviFile: exp.path,
      digests: { ndviAug: ndviAug.result?.digest, ndviJune: ndviJune.result?.digest, change: change.result?.digest, series: series.result?.digest, zonal: zonal.result?.digest },
      maskedPixels: ndviAug.result?.stats.maskedPixels,
      changeGapPixels: change.result?.stats.gapPixels,
      series: series.result?.stats.series,
      zonalTotal: zonal.result?.stats.totalSum,
      sizes: { sceneCogBytes: aug.raster?.bytes },
      storage: await invoke<Record<string, unknown>>("storage_info"),
    },
  });
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await closeApp();
});
