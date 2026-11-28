/**
 * Desktop (installed app, Tauri + WebView2), cartography gate, networking blocked: the same checks as
 * the web spec on this device. Driven by tests/gates/cartography/gate.py (SOLVOR_DESKTOP_CDP,
 * SOLVOR_CARTOGRAPHY_* variables); exports land in SOLVOR_EXPORT_DIR.
 */
import path from "node:path";
import { type Browser, type Page, chromium, expect, test } from "@playwright/test";
import { waitMapIdle } from "./helpers";
import { type Adapter, chartFilter, comparison, printAndExport, record, styleEditor } from "./cartography-shared";

const CDP = process.env.SOLVOR_DESKTOP_CDP ?? "http://127.0.0.1:9333";
const NAME = "Cartography desktop";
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
  target: "desktop",
  projectId: () => projectId,
  async importFile(file) {
    const probe = await invoke<{ report: { rasters: Array<{ key: string }>; layers: Array<{ key: string }> } }>("ud_probe_paths", { paths: [file] });
    const key = probe.report.rasters[0]?.key ?? probe.report.layers[0]?.key;
    const r = await invoke<{ dataset: { id: string; name: string } }>("ud_import", { projectId, options: { key } });
    return r.dataset;
  },
  async getDoc() {
    const p = await invoke<{ revision: number; document: Record<string, unknown> }>("open_project", { id: projectId });
    return { revision: p.revision, document: p.document as never };
  },
  async saveDoc(document, baseRevision) {
    await invoke("save_project", { id: projectId, document, baseRevision });
  },
  async reopen() {
    await page.reload();
    await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible({ timeout: 30_000 });
    await page.getByRole("button", { name: NAME, exact: true }).click();
    await waitMapIdle(page, 60_000);
  },
  aggregate: (source, req) => invoke("carto_aggregate", { projectId, request: { source, ...req } }),
  async captureFile(p, action, label) {
    const box = label === "style" || label === "legend" ? p.getByTestId("handoff-message") : p.getByTestId("export-result");
    const before = (await box.count()) ? await box.textContent() : null;
    await action();
    await expect.poll(async () => ((await box.count()) ? await box.textContent() : null), { timeout: 120_000 }).not.toBe(before);
    const text = (await box.textContent()) ?? "";
    const m = /Saved (.+?)(?: · |$)/.exec(text);
    if (!m?.[1]) throw new Error(`${label}: ${text}`);
    return m[1];
  },
};

test("@offline linked imagery comparison, a chart filters the map, styles, print and every export format on a clean install", async () => {
  test.setTimeout(900_000);
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible({ timeout: 60_000 });
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await page.getByLabel("Project name").fill(NAME);
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await waitMapIdle(page, 60_000);
  projectId = (await invoke<Array<{ id: string; name: string }>>("list_projects")).find((p) => p.name === NAME)?.id ?? "";
  expect(projectId).not.toBe("");
  const canary = await page.evaluate(() => fetch("https://example.com/", { cache: "no-store" }).then(() => "reached", () => "blocked"));
  expect(canary).toBe("blocked");
  requests.splice(0);
  await comparison(adapter, page, { narrow: false });
  await chartFilter(adapter, page);
  await styleEditor(adapter, page);
  await printAndExport(adapter, page);
  const api = await invoke<{ sceneDigest: string; width: number; height: number; path: string }>("layout_export", { projectId, layoutId: "layout-a4", request: { format: "png", dpi: 100 }, document: null, dir: path.join(process.env.SOLVOR_CARTOGRAPHY_DIR ?? ".", "desktop-api") });
  const external = requests.filter((u) => !/^(https?:\/\/(tauri|ipc|solvor)\.localhost|data:|blob:)/.test(u));
  record("desktop", { apiExport: { digest: api.sceneDigest, width: api.width, height: api.height, path: api.path }, projectId, externalRequests: external, canary });
  expect(external).toEqual([]);
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  await page.evaluate(() => (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke("plugin:window|close", { label: "main" })).catch(() => undefined);
});
