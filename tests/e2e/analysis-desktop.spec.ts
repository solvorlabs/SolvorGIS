/**
 * Desktop (Tauri + WebView2), analysis gate, networking blocked. Driven by tests/gates/analysis/gate.py:
 *   @analysis  example project → the reference chain built in the Analyze panel (clipped road
 *              buffer → boundary join) → outputs exported → country-scale trial cancelled while
 *              the map is used, retried, cancelled → a new trial left running as the app closes
 *   @resume    relaunch: the interrupted job is failed/interrupted and retryable; retry runs it
 * Environment: SOLVOR_DESKTOP_CDP, SOLVOR_ANALYSIS_OUT (facts for the gate), SOLVOR_EXPORT_DIR (set on
 * the app by the gate).
 */
import { readFileSync, writeFileSync } from "node:fs";
import { type Browser, type Page, chromium, expect, test } from "@playwright/test";
import { jumpTo, waitMapIdle } from "./helpers";

const CDP = process.env.SOLVOR_DESKTOP_CDP ?? "http://127.0.0.1:9333";
const CANARY = "https://example.com/";

let browser: Browser;
let page: Page;
const requests: string[] = [];

let reattaching: Promise<void> | null = null;
let closing = false;

/** Attach to the app's page. WebView2's debugging target can detach after a heavy map render
 * while the document lives on (seen on this machine without any analysis code): re-attach. */
async function attach() {
  browser = await chromium.connectOverCDP(CDP);
  page = browser.contexts()[0]?.pages().find((p) => !p.url().startsWith("devtools")) as Page;
  page.on("request", (r) => requests.push(r.url()));
  page.on("close", () => {
    if (closing) return;
    console.log(`[desktop] debugging target detached at ${new Date().toISOString()}; re-attaching`);
    reattaching = attach().catch((e: unknown) => console.log(`[desktop] re-attach failed: ${String(e).slice(0, 200)}`));
  });
}

async function live(): Promise<void> {
  if (page.isClosed() && reattaching) await reattaching;
}

test.beforeAll(async () => {
  await attach();
  page.on("crash", () => console.log(`[desktop] renderer crashed at ${new Date().toISOString()}`));
  page.on("console", (m) => m.type() === "error" && console.log(`[desktop console] ${m.text().slice(0, 300)}`));
  await page.waitForLoadState("domcontentloaded");
});

test.afterAll(async () => {
  const external = requests.filter((u) => u !== CANARY && !/^(https?:\/\/(tauri|ipc|solvor)\.localhost|blob:|data:)/.test(u));
  expect(external, `external requests: ${external.slice(0, 5).join(", ")}`).toEqual([]);
  await browser?.close();
});

type TauriWindow = { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> } };
const invoke = <T,>(cmd: string, args?: unknown) => page.evaluate(([c, a]) => (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke(c as string, a), [cmd, args] as const) as Promise<T>;
const closeApp = () => {
  closing = true;
  return invoke("plugin:window|close", { label: "main" }).catch(() => undefined);
};

function state(): Record<string, unknown> {
  try {
    return JSON.parse(readFileSync(process.env.SOLVOR_ANALYSIS_OUT ?? "", "utf8")) as Record<string, unknown>;
  } catch {
    return {};
  }
}
const record = (v: Record<string, unknown>) => process.env.SOLVOR_ANALYSIS_OUT && writeFileSync(process.env.SOLVOR_ANALYSIS_OUT, JSON.stringify({ ...state(), ...v }, null, 1));

const form = () => page.getByTestId("analysis-form");
const jobItem = (tool: string) => page.getByTestId("job-item").and(page.locator(`[data-tool="${tool}"]`)).first();

type Job = { id: string; chain: string; step: number; state: string; generation: number; error: { code: string; retryable?: boolean } | null; result: { outputs: string[]; digest: string; featureCount: number; stats: Record<string, unknown> } | null };

// Density of every building centroid at 10 m over the Netherlands with a 3 km kernel (minutes).
const TRIAL = {
  tool: "kde",
  input: { kind: "public", logicalId: "osm.buildings" },
  bandwidthM: 3000,
  cellM: 10,
  extent: [3.3, 50.7, 7.3, 53.6],
  options: { invalid: "repair", outputName: "Country-scale trial" },
};

async function openAnalyze() {
  await waitMapIdle(page);
  await page.getByRole("button", { name: "Analyze", exact: true }).click();
  await expect(page.getByTestId("analyze-panel")).toBeVisible();
}

test("@analysis reference chain offline, cancel a country-scale trial while panning, retry, close with a job running", async () => {
  test.setTimeout(900_000);
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await page.getByLabel("Project name").fill("Analysis desktop");
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await openAnalyze();
  const projectId = (await invoke<Array<{ id: string; name: string }>>("list_projects")).find((p) => p.name === "Analysis desktop")?.id ?? "";
  expect(projectId).not.toBe("");
  await page.getByTestId("tool-buffer").click();
  await form().getByLabel("Only features in the current map view").uncheck();
  await form().getByLabel("Layer", { exact: true }).selectOption("pub:osm.roads");
  await form().getByLabel("Layer filter").fill(`"class" IN ('primary', 'secondary', 'tertiary')`);
  await form().getByLabel("Distance", { exact: true }).fill("25");
  await page.getByTestId("analysis-add-step").click();
  await page.getByTestId("tool-clip").click();
  await form().getByLabel("Layer to clip", { exact: true }).selectOption("step:0");
  await form().getByLabel("Clip polygons", { exact: true }).selectOption("pub:osm.boundaries");
  await form().getByLabel("Clip polygons filter").fill(`"name" = 'Delft' AND "admin_level" = 8`);
  await form().getByLabel("Lower-dimension pieces").selectOption("drop");
  await page.getByTestId("analysis-add-step").click();
  await page.getByTestId("tool-spatialJoin").click();
  await form().getByLabel("Target layer", { exact: true }).selectOption("step:1");
  await form().getByLabel("Join layer", { exact: true }).selectOption("pub:osm.boundaries");
  await form().getByLabel("Join layer filter").fill(`"admin_level" = 8`);
  await form().getByLabel("Matches").selectOption("oneToOne");
  await page.getByTestId("analysis-run").click();
  await expect(jobItem("spatialJoin")).toHaveAttribute("data-state", "succeeded", { timeout: 180_000 });
  const jobs = (await invoke<{ jobs: Job[] }>("jobs_list", { projectId, limit: 20 })).jobs;
  const chainId = jobs.find((j) => j.state === "succeeded")?.chain;
  const chain = jobs.filter((j) => j.chain === chainId).sort((a, b) => a.step - b.step);
  expect(chain.map((j) => j.state)).toEqual(["succeeded", "succeeded", "succeeded"]);
  const exported: string[] = [];
  for (const j of chain.slice(1)) {
    const r = await invoke<{ path: string }>("ud_export", { projectId, id: j.result?.outputs[0], format: "gpkg", crs: null, dir: null });
    exported.push(r.path);
  }
  record({ desktop: { chain: chain.map((j) => ({ id: j.id, digest: j.result?.digest, features: j.result?.featureCount })), clipFile: exported[0], joinFile: exported[1] } });

  // Country-scale trial: the map stays usable while the worker process runs.
  const views: Array<[[number, number], number]> = [[[4.33, 52.0], 14], [[4.37, 52.02], 15], [[4.35, 52.01], 16]];
  const measure = async () => {
    const out: number[] = [];
    for (const [c, z] of views) {
      await live();
      const t0 = Date.now();
      try {
        await jumpTo(page, c, z);
      } catch (e) {
        if (!page.isClosed()) throw e;
        await live();
        await jumpTo(page, c, z);
      }
      await waitMapIdle(page);
      out.push(Date.now() - t0);
    }
    return out;
  };
  await measure();
  const baseline = await measure();
  const sub = await invoke<{ jobs: Job[] }>("jobs_submit", { projectId, body: { name: "Country-scale trial", steps: [{ spec: TRIAL }] } });
  const trial = sub.jobs[0] as Job;
  await live();
  const item = page.locator(`[data-job="${trial.id}"]`);
  await expect(item).toContainText(/density \d+%/, { timeout: 60_000 });
  const during = await measure();
  await live();
  const t0 = Date.now();
  const ping = await invoke<{ jobs: Job[] }>("jobs_list", { projectId, limit: 1 });
  const ipcMs = Date.now() - t0;
  expect(ping.jobs.length).toBe(1);
  record({ desktopTrialTimings: { baselineMapIdleMs: baseline, mapIdleMs: during, ipcMs } });
  expect(ipcMs).toBeLessThan(2_000);
  expect(Math.max(...during)).toBeLessThan(Math.max(5_000, 2 * Math.max(...baseline)));
  await live();
  const c0 = Date.now();
  await page.locator(`[data-job="${trial.id}"]`).getByTestId("job-cancel").click();
  await expect(item).toHaveAttribute("data-state", "cancelled", { timeout: 30_000 });
  const cancelMs = Date.now() - c0;
  await item.getByTestId("job-retry").click();
  await expect(item).toContainText("attempt 2", { timeout: 30_000 });
  await expect(item).toContainText(/density \d+%/, { timeout: 60_000 });
  await item.getByTestId("job-cancel").click();
  await expect(item).toHaveAttribute("data-state", "cancelled", { timeout: 30_000 });
  // Offline: the canary is blocked.
  const canary = await page.evaluate((u) => fetch(u, { cache: "no-store" }).then(() => "reached", () => "blocked"), CANARY);
  expect(canary).toBe("blocked");
  // Leave a new trial running and close the app: the next start must recover it.
  const again = await invoke<{ jobs: Job[] }>("jobs_submit", { projectId, body: { name: "Interrupted trial", steps: [{ spec: TRIAL }] } });
  const interrupted = again.jobs[0] as Job;
  await expect(page.locator(`[data-job="${interrupted.id}"]`)).toContainText(/density \d+%/, { timeout: 60_000 });
  record({ projectId, trialJob: trial.id, interruptedJob: interrupted.id, desktopTrial: { baselineMapIdleMs: baseline, mapIdleMs: during, ipcMs, cancelMs } });
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await closeApp();
});

test("@resume relaunch: the interrupted job is retryable and runs again", async () => {
  test.setTimeout(300_000);
  await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: "Analysis desktop", exact: true }).click();
  await openAnalyze();
  const s = state();
  const item = page.locator(`[data-job="${s.interruptedJob}"]`);
  await expect(item).toHaveAttribute("data-state", "failed", { timeout: 30_000 });
  await expect(item.getByTestId("job-error")).toContainText("the app closed while this job was running");
  const before = await invoke<Job>("jobs_get", { id: s.interruptedJob });
  expect(before.error?.code).toBe("interrupted");
  expect(before.error?.retryable).toBe(true);
  await item.getByTestId("job-retry").click();
  await expect(item).toContainText(/density \d+%/, { timeout: 60_000 });
  await item.getByTestId("job-cancel").click();
  await expect(item).toHaveAttribute("data-state", "cancelled", { timeout: 30_000 });
  const after = await invoke<Job>("jobs_get", { id: s.interruptedJob });
  expect(after.generation).toBe(2);
  // Earlier results are still there after the restart.
  const jobs = (await invoke<{ jobs: Job[] }>("jobs_list", { projectId: s.projectId, limit: 20 })).jobs;
  expect(jobs.filter((j) => j.state === "succeeded").length).toBeGreaterThanOrEqual(3);
  record({ resume: { interruptedCode: before.error?.code, retryGeneration: after.generation } });
});
