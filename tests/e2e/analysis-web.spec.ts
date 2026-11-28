/**
 * Hosted web, analysis gate: the reference analysis chain built in the Analyze panel (clipped road
 * buffer → public boundary join), a batch, a choice prompt answered from the job list, recipe
 * replay with identical digests, and a country-scale trial cancelled mid-run while the map is
 * used, then retried. Started by tests/gates/analysis/gate.py, which provides SOLVOR_ANALYSIS_OUT (facts
 * written for the gate: digests, output GeoJSON paths, trial job id, map timings).
 */
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { type Page, expect, test } from "@playwright/test";
import { jumpTo, randomCredentials, waitMapIdle } from "./helpers";

test.describe.configure({ mode: "serial" });

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const OUT_DIR = process.env.SOLVOR_ANALYSIS_DIR ?? path.join(ROOT, "tests", "proof-output", "analysis");
const owner = randomCredentials();
let projectUrl = "";
// Density of every building centroid (≈ 94 000) at 10 m over the Netherlands with a 3 km
// kernel: minutes of work, far longer than the test.
const TRIAL = {
  tool: "kde",
  input: { kind: "public", logicalId: "osm.buildings" },
  bandwidthM: 3000,
  cellM: 10,
  extent: [3.3, 50.7, 7.3, 53.6],
  options: { invalid: "repair", outputName: "Country-scale trial" },
};
let projectId = "";

function record(v: Record<string, unknown>) {
  const f = process.env.SOLVOR_ANALYSIS_OUT;
  if (!f) return;
  let prev: Record<string, unknown>;
  try {
    prev = JSON.parse(readFileSync(f, "utf8")) as Record<string, unknown>;
  } catch {
    prev = {};
  }
  writeFileSync(f, JSON.stringify({ ...prev, ...v }, null, 1));
}

async function open(page: Page, first = false, fresh = false) {
  await page.goto("/");
  if (fresh) {
    // A new example project of the same account (no results from earlier tests on the map).
    await page.getByLabel("Email").fill(owner.email);
    await page.getByLabel(/^Password/).fill(owner.password);
    await page.getByRole("button", { name: "Sign in" }).click();
    await page.getByRole("button", { name: /Open the example project/ }).click();
    await expect(page).toHaveURL(/\/p\/project_/);
    projectId = page.url().split("/p/")[1] ?? "";
  } else if (first) {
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
  await page.getByRole("button", { name: "Analyze", exact: true }).click();
  await expect(page.getByTestId("analyze-panel")).toBeVisible();
}

const form = (page: Page) => page.getByTestId("analysis-form");
const jobItem = (page: Page, tool: string) => page.getByTestId("job-item").and(page.locator(`[data-tool="${tool}"]`)).first();

async function api<T>(page: Page, method: string, url: string, data?: unknown): Promise<T> {
  const r = await page.request.fetch(url, { method, data, headers: { "X-Solvor-Request": "1" } });
  expect(r.ok(), `${method} ${url}: ${r.status()} ${await r.text()}`).toBe(true);
  return (await r.json()) as T;
}

type Job = { id: string; chain: string; step: number; state: string; result: { outputs: string[]; digest: string; featureCount: number; stats: Record<string, unknown> } | null };

async function saveOutput(page: Page, j: Job, name: string): Promise<string> {
  const id = j.result?.outputs[0];
  const body = await page.request.get(`/api/v1/projects/${projectId}/datasets/${id}/geojson`);
  expect(body.ok()).toBe(true);
  const file = path.join(OUT_DIR, `web-${name}.geojson`);
  writeFileSync(file, await body.body());
  return file;
}

test("ANALYSIS-01/02/05: clipped road buffer → boundary join, built as a chain in the Analyze panel", async ({ page }) => {
  test.setTimeout(600_000);
  await open(page, true);
  // Step 1: buffer the main roads (whole data set, not just the view: reproducible).
  await page.getByTestId("tool-buffer").click();
  await form(page).getByLabel("Only features in the current map view").uncheck();
  await form(page).getByLabel("Layer", { exact: true }).selectOption("pub:osm.roads");
  await form(page).getByLabel("Layer filter").fill(`"class" IN ('primary', 'secondary', 'tertiary')`);
  await form(page).getByLabel("Distance", { exact: true }).fill("25");
  await page.getByTestId("analysis-add-step").click();
  // Step 2: clip to the Delft municipality.
  await page.getByTestId("tool-clip").click();
  await expect(page.getByTestId("chain-draft")).toContainText("Buffer");
  await form(page).getByLabel("Layer to clip", { exact: true }).selectOption("step:0");
  await form(page).getByLabel("Clip polygons", { exact: true }).selectOption("pub:osm.boundaries");
  await form(page).getByLabel("Clip polygons filter").fill(`"name" = 'Delft' AND "admin_level" = 8`);
  await form(page).getByLabel("Lower-dimension pieces").selectOption("drop");
  await page.getByTestId("analysis-add-step").click();
  // Step 3: join with the municipal boundaries.
  await page.getByTestId("tool-spatialJoin").click();
  await form(page).getByLabel("Target layer", { exact: true }).selectOption("step:1");
  await form(page).getByLabel("Join layer", { exact: true }).selectOption("pub:osm.boundaries");
  await form(page).getByLabel("Join layer filter").fill(`"admin_level" = 8`);
  await form(page).getByLabel("Matches").selectOption("oneToOne");
  await expect(page.getByTestId("analysis-run")).toHaveText("Run chain (3 steps)");
  await page.getByTestId("analysis-run").click();
  await expect(page.getByTestId("analysis-message")).toHaveText("Started 3 jobs.");
  await expect(jobItem(page, "spatialJoin")).toHaveAttribute("data-state", "succeeded", { timeout: 180_000 });
  await expect(jobItem(page, "buffer")).toHaveAttribute("data-state", "succeeded");
  // The final result is drawn on the map; intermediate results stay in the project.
  await expect(page.locator('li[aria-label^="Spatial join of"]')).toBeVisible({ timeout: 30_000 });
  const jobs = (await api<{ jobs: Job[] }>(page, "GET", `/api/v1/projects/${projectId}/jobs`)).jobs;
  const chain = jobs.filter((j) => j.chain === jobs.find((x) => x.state === "succeeded")?.chain).sort((a, b) => a.step - b.step);
  expect(chain.map((j) => j.state)).toEqual(["succeeded", "succeeded", "succeeded"]);
  const [buf, clip, join] = chain as [Job, Job, Job];
  expect(join.result?.stats.matched).toBe(clip.result?.featureCount);
  record({
    web: {
      chain: chain.map((j) => ({ id: j.id, digest: j.result?.digest, features: j.result?.featureCount })),
      clipFile: await saveOutput(page, clip, "clip"),
      joinFile: await saveOutput(page, join, "join"),
      bufferFeatures: buf.result?.featureCount,
    },
  });
  // Reproducible analysis: save the chain as a recipe and run it again.
  await jobItem(page, "spatialJoin").getByLabel("Recipe name").fill("Delft road buffer");
  await jobItem(page, "spatialJoin").getByTestId("recipe-save").click();
  await expect(page.getByTestId("recipe-item")).toContainText("Delft road buffer");
  await page.getByTestId("recipe-replay").first().click();
  await expect(page.getByTestId("replay-result")).toHaveText("Replayed: identical results (same digests).", { timeout: 180_000 });
});

test("ANALYSIS-05 batch and a choice prompt answered from the job list", async ({ page }) => {
  test.setTimeout(600_000);
  await open(page);
  await page.getByTestId("tool-centroid").click();
  await form(page).getByLabel("Only features in the current map view").uncheck();
  // Some public polygons are invalid: choose explicitly (otherwise the job asks).
  await form(page).getByLabel("Invalid geometries").selectOption("repair");
  await page.getByTestId("batch-toggle").check();
  await page.getByTestId("batch-list").getByLabel("Water bodies (public)").check();
  await page.getByTestId("batch-list").getByLabel("Land use and parks (public)").check();
  await expect(page.getByTestId("analysis-run")).toHaveText("Run batch (2)");
  await page.getByTestId("analysis-run").click();
  await expect(page.getByTestId("analysis-message")).toHaveText("Started 2 jobs.");
  const centroids = page.getByTestId("job-item").and(page.locator('[data-tool="centroid"]'));
  await expect(centroids).toHaveCount(2);
  await expect(centroids.nth(0)).toHaveAttribute("data-state", "succeeded", { timeout: 120_000 });
  await expect(centroids.nth(1)).toHaveAttribute("data-state", "succeeded", { timeout: 120_000 });
  // Intersecting land use with itself: neighbouring polygons touch along edges, a dimensional
  // collapse. The job asks; the answer re-runs it.
  await page.getByRole("button", { name: "All tools" }).click().catch(() => undefined);
  await jumpTo(page, [4.3575, 52.0115], 15);
  await page.getByTestId("tool-intersection").click();
  await form(page).getByLabel("Only features in the current map view").check();
  await form(page).getByLabel("Layer", { exact: true }).selectOption("pub:osm.landuse");
  await form(page).getByLabel("Overlay layer", { exact: true }).selectOption("pub:osm.landuse");
  await form(page).getByLabel("Invalid geometries").selectOption("repair");
  await page.getByTestId("analysis-run").click();
  const inter = jobItem(page, "intersection");
  await expect(inter).toHaveAttribute("data-state", "failed", { timeout: 120_000 });
  await expect(inter.getByTestId("job-error")).toContainText("lower dimension");
  await inter.getByTestId("job-choice").filter({ hasText: "Drop" }).click();
  await expect(page.getByTestId("job-item").first()).toHaveAttribute("data-state", "succeeded", { timeout: 120_000 });
});

test("Country-scale trial: cancel mid-run while the map stays responsive, then retry", async ({ page }) => {
  test.setTimeout(600_000);
  await open(page, false, true);
  const views: Array<[[number, number], number]> = [[[4.33, 52.0], 14], [[4.37, 52.02], 15], [[4.35, 52.01], 13]];
  const measure = async () => {
    const out: number[] = [];
    for (const [c, z] of views) {
      const t0 = Date.now();
      await jumpTo(page, c, z);
      await waitMapIdle(page);
      out.push(Date.now() - t0);
    }
    return out;
  };
  // Baseline without a running job (tiles already cached once, then measured).
  await measure();
  const baseline = await measure();
  const res = await api<{ jobs: Job[] }>(page, "POST", `/api/v1/projects/${projectId}/jobs`, {
    name: "Country-scale trial",
    steps: [{ spec: TRIAL }],
  });
  const trial = res.jobs[0] as Job;
  record({ trialJob: trial.id });
  const item = page.locator(`[data-job="${trial.id}"]`);
  await expect(item).toHaveAttribute("data-state", "running", { timeout: 60_000 });
  await expect(item).toContainText(/density \d+%/, { timeout: 60_000 });
  // The map stays responsive while the worker runs: the same pan/zoom sequence renders to idle.
  const timings = await measure();
  const frame = await page.evaluate(() => new Promise<number>((r) => {
    const t0 = performance.now();
    requestAnimationFrame(() => requestAnimationFrame(() => r(performance.now() - t0)));
  }));
  record({ webTrialTimings: { baselineMapIdleMs: baseline, mapIdleMs: timings, twoFramesMs: Math.round(frame) } });
  // Responsive: frames keep flowing and the same views still render to idle within a bounded
  // slowdown of the baseline.
  expect(frame).toBeLessThan(250);
  expect(Math.max(...timings)).toBeLessThan(Math.max(5_000, 2 * Math.max(...baseline)));
  const t0 = Date.now();
  await item.getByTestId("job-cancel").click();
  await expect(item).toHaveAttribute("data-state", "cancelled", { timeout: 30_000 });
  const cancelMs = Date.now() - t0;
  // Retry: a new generation starts; cancel it again.
  await item.getByTestId("job-retry").click();
  await expect(item).toContainText("attempt 2", { timeout: 30_000 });
  await expect(item).toHaveAttribute("data-state", "running", { timeout: 60_000 });
  await item.getByTestId("job-cancel").click();
  await expect(item).toHaveAttribute("data-state", "cancelled", { timeout: 30_000 });
  const after = await api<Job & { generation: number; error: { code: string } }>(page, "GET", `/api/v1/jobs/${trial.id}`);
  expect(after.generation).toBe(2);
  expect(after.error.code).toBe("cancelled");
  record({ webTrial: { baselineMapIdleMs: baseline, mapIdleMs: timings, twoFramesMs: Math.round(frame), cancelMs, generation: after.generation } });
});
