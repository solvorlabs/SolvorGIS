/**
 * Desktop (Tauri + WebView2), location gate, networking blocked: the same checks as the web spec on
 * this device. Driven by tests/gates/location/gate.py (SOLVOR_DESKTOP_CDP, SOLVOR_LOCATION_* variables).
 */
import { type Browser, type Page, chromium, expect, test } from "@playwright/test";
import { waitMapIdle } from "./helpers";
import { type Adapter, type Job, jobChecks, record, routeChecks, searchChecks, uiFlow } from "./location-shared";

const CDP = process.env.SOLVOR_DESKTOP_CDP ?? "http://127.0.0.1:9333";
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

/** Like `invoke`, but returns `{ error }` instead of throwing (typed command errors). */
const attempt = (cmd: string, args?: unknown) =>
  page.evaluate(
    ([c, a]) => (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke(c as string, a).catch((e: unknown) => ({ error: e })),
    [cmd, args] as const,
  ) as Promise<Record<string, unknown>>;

const adapter: Adapter = {
  info: () => invoke("location_info"),
  search: (q, near, radiusM) => invoke("location_search", { body: { q, near: near ?? null, radiusM: radiusM ?? null, limit: 10 } }),
  reverse: (q) => invoke("location_reverse", { body: q }),
  coords: (text, datum) => invoke("location_coordinates", { body: { text, datum: datum ?? "wgs84" } }),
  route: (req) => attempt("routing_route", { body: req }),
  optimize: (req) => invoke("routing_optimize", { body: req }),
  datasets: () => invoke("ud_list", { projectId }),
  submit: async (name, steps) => (await invoke<{ jobs: Job[] }>("jobs_submit", { projectId, body: { name, steps } })).jobs,
  get: (id) => invoke("jobs_get", { id }),
  exportFile: async (id, format) => (await invoke<{ path: string }>("ud_export", { projectId, id, format, crs: null, dir: null })).path,
  terrainSources: async () => (await invoke<{ sources: Array<{ id: string }> }>("terrain_sources", { projectId })).sources,
  profile: (body) => invoke("terrain_profile", { projectId, body }),
  estimate: (request) => invoke("pkg_estimate", { projectId, request }),
};

test("@offline place search to a constrained route, catchment, population, matrix and every route action on this device", async () => {
  test.setTimeout(1_200_000);
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await page.getByLabel("Project name").fill("Location desktop");
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await waitMapIdle(page);
  projectId = (await invoke<Array<{ id: string; name: string }>>("list_projects")).find((p) => p.name === "Location desktop")?.id ?? "";
  expect(projectId).not.toBe("");
  const canary = await page.evaluate(() => fetch("https://example.com/", { cache: "no-store" }).then(() => "reached", () => "blocked"));
  expect(canary).toBe("blocked");
  requests.splice(0);
  for (const f of [process.env.SOLVOR_LOCATION_ORIGINS ?? "", process.env.SOLVOR_LOCATION_DESTS ?? ""]) {
    const probe = await invoke<{ report: { layers: Array<{ key: string }> } }>("ud_probe_paths", { paths: [f] });
    await invoke("ud_import", { projectId, options: { key: probe.report.layers[0]?.key } });
  }
  await uiFlow("desktop", adapter, page);
  await searchChecks("desktop", adapter);
  await routeChecks("desktop", adapter);
  await jobChecks("desktop", adapter, page);
  const external = requests.filter((u) => !/^(https?:\/\/(tauri|ipc|solvor)\.localhost|data:|blob:)/.test(u));
  record("desktop", { externalRequests: external });
  expect(external).toEqual([]);
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await page.evaluate(() => (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke("plugin:window|close", { label: "main" })).catch(() => undefined);
});
