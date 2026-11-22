/**
 * Desktop (Tauri + WebView2) with networking blocked: the same Phase 1 flows against the local
 * adapter and the on-disk data set. Started by tests/phase1/exit_gate.py, which launches the app
 * with --remote-debugging-port, a fresh workspace, and relaunches it between the two sessions.
 */
import { writeFileSync } from "node:fs";
import { type Browser, type Page, chromium, expect, test } from "@playwright/test";
import { SINGLE_FILL_OPACITY, featurePoint, geodesicDistance, jumpTo, mapBox, mapState, styleLayer, unproject, unselectedFillOpacity, waitMapIdle } from "./helpers";

const CDP = process.env.SOLVOR_DESKTOP_CDP ?? "http://127.0.0.1:9333";
const CANARY = "https://example.com/";
const EXPECTED = JSON.parse(process.env.SOLVOR_EXPECTED ?? "{}") as { elevation?: { lngLat: [number, number]; m: number } };

let browser: Browser;
let page: Page;
const requests: string[] = [];

test.beforeAll(async () => {
  browser = await chromium.connectOverCDP(CDP);
  const ctx = browser.contexts()[0];
  page = ctx?.pages().find((p) => !p.url().startsWith("devtools")) as Page;
  page.on("request", (r) => requests.push(r.url()));
  await page.waitForLoadState("domcontentloaded");
});

test.afterAll(async () => {
  // No request may leave the device: only the app, IPC and data protocols are allowed.
  // The deliberate canary (asserted to fail in session 1) is the only allowed exception.
  const external = requests.filter((u) => u !== CANARY && !/^(https?:\/\/(tauri|ipc|solvor)\.localhost|blob:|data:)/.test(u));
  expect(external, `external requests: ${external.slice(0, 5).join(", ")}`).toEqual([]);
  await browser?.close();
});

type TauriWindow = { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> } };
const invoke = (cmd: string, args?: unknown) => page.evaluate(([c, a]) => (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke(c as string, a), [cmd, args] as const);

test("@session1 offline first launch, inspect, exact selection, edit, measure, then close", async () => {
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText(/Offline, using data on this device/)).toBeVisible();
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await waitMapIdle(page);

  // Identify from local tiles
  await jumpTo(page, [4.3585, 52.0116], 17);
  const p = await featurePoint(page, "-fill", "buildings");
  await page.mouse.click(p.x, p.y);
  await expect(page.getByTestId("feature-popup")).toContainText(`ID ${p.id}`);

  // Exact box selection equals the local engine oracle
  const box = await mapBox(page);
  const a = { x: box.x + box.width * 0.35, y: box.y + box.height * 0.35 };
  const b = { x: box.x + box.width * 0.6, y: box.y + box.height * 0.6 };
  // Geographic corners *before* the drag: the selection opens the Inspect panel, which resizes the map.
  const [x0, y0] = await unproject(page, a.x, a.y);
  const [x1, y1] = await unproject(page, b.x, b.y);
  await page.getByTestId("tool-select-box").click();
  await page.mouse.move(a.x, a.y);
  await page.mouse.down();
  await page.mouse.move(b.x, b.y, { steps: 8 });
  await page.mouse.up();
  await expect(page.getByTestId("selection-summary")).toContainText("selected by box");
  const groups = await page.locator(".selection-group h3").allTextContents();
  const uiBy: Record<string, number> = {};
  for (const g of groups) {
    const m = g.match(/^(.*?)\s*\((\d+)\)$/);
    if (m) uiBy[(m[1] ?? "").trim()] = Number(m[2]);
  }
  const geometry = { type: "Polygon", coordinates: [[[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]] };
  const titles: Record<string, string> = { "osm.buildings": "Buildings", "osm.water": "Water bodies", "osm.pois": "Shops and amenities" };
  const oracleBy: Record<string, number> = {};
  for (const [ds, title] of Object.entries(titles)) {
    const r = (await invoke("query_features", { query: { datasetLogicalId: ds, geometry, predicate: "intersects" } })) as { ids: number[] };
    if (r.ids.length) oracleBy[title] = r.ids.length;
  }
  expect(uiBy, `UI groups ${JSON.stringify(groups)}`).toEqual(oracleBy);
  await page.keyboard.press("Escape");

  // Add a public layer from the local catalogue, reorder, opacity, basemap, bookmark
  await page.getByRole("button", { name: "Browse Data" }).click();
  const roads = page.locator(".catalog-item", { hasText: "Roads and paths" });
  await expect(roads.getByRole("button", { name: "Available offline" })).toBeVisible();
  await roads.getByRole("button", { name: "Add to map" }).click();
  await page.getByRole("button", { name: "Move Base data up" }).click();
  await page.getByRole("slider", { name: "Buildings opacity" }).fill("40");
  await page.getByRole("radio", { name: "Terrain" }).check();
  await waitMapIdle(page);
  const bFill = `u-${await page.locator('li[aria-label="Buildings"]').getAttribute("data-layer-id")}-fill`;
  expect(unselectedFillOpacity(await styleLayer(page, bFill))).toBeCloseTo(SINGLE_FILL_OPACITY * 0.4, 6);
  expect((await mapState(page)).layers).toContain("bm-hillshade");
  await page.getByRole("button", { name: "Bookmarks", exact: true }).click();
  await page.getByLabel("Bookmark name").fill("Oude Kerk");
  await page.getByRole("button", { name: "Save current view" }).click();
  await page.getByLabel("Project name").fill("Desktop exit gate");

  // Measurement and DEM elevation sample against the independent expectation
  await jumpTo(page, [4.3571, 52.0116], 15);
  const mb = await mapBox(page);
  await page.getByTestId("tool-measure-distance").click();
  const q1 = { x: mb.x + mb.width * 0.3, y: mb.y + mb.height * 0.5 };
  const q2 = { x: mb.x + mb.width * 0.7, y: mb.y + mb.height * 0.45 };
  await page.mouse.click(q1.x, q1.y);
  await page.mouse.click(q2.x, q2.y);
  await page.keyboard.press("Enter");
  const exp = geodesicDistance(await unproject(page, q1.x, q1.y), await unproject(page, q2.x, q2.y));
  const m = ((await page.getByTestId("measure-readout").textContent()) ?? "").match(/Distance ([\d.]+) (m|km)/);
  expect(Math.abs(Number(m?.[1]) * (m?.[2] === "km" ? 1000 : 1) - exp) / exp).toBeLessThan(0.002);
  if (EXPECTED.elevation) {
    await jumpTo(page, EXPECTED.elevation.lngLat, 16);
    await page.getByTestId("tool-elevation").click();
    // Space samples at the map centre (keyboard path) — the canvas must have focus.
    await page.locator(".maplibregl-canvas").focus();
    await page.keyboard.press(" ");
    await expect(page.getByTestId("measure-readout")).toContainText(/Elevation -?\d+\.\d\d m/);
    const z = Number(((await page.getByTestId("measure-readout").textContent()) ?? "").match(/Elevation (-?[\d.]+) m/)?.[1]);
    expect(Math.abs(z - EXPECTED.elevation.m)).toBeLessThan(0.02);
  }
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });

  // Network denial canary: a direct request to a public host must fail.
  const canary = await page.evaluate((u) => fetch(u, { cache: "no-store" }).then(() => "reached", () => "blocked"), CANARY);
  expect(canary).toBe("blocked");

  // Close the app window (autosave is flushed by the close handler).
  await invoke("plugin:window|close", { label: "main" }).catch(() => undefined);
});

test("@session2 relaunch and reopen: the saved project is intact", async () => {
  await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: "Desktop exit gate", exact: true }).click();
  await waitMapIdle(page);
  await expect(page.getByLabel("Project name")).toHaveValue("Desktop exit gate");
  await expect(page.getByRole("slider", { name: "Buildings opacity" })).toHaveValue("40");
  await expect(page.getByRole("radio", { name: "Terrain" })).toBeChecked();
  const tree = page.getByRole("list", { name: "Layer tree, top layer first" });
  await expect(tree.locator(":scope > li").first()).toHaveAttribute("aria-label", "Roads and paths");
  await expect(tree.locator(":scope > li").nth(1)).toHaveAttribute("aria-label", "Base data");
  await page.getByRole("button", { name: "Bookmarks", exact: true }).click();
  await page.getByRole("button", { name: "Oude Kerk", exact: true }).click();
  await waitMapIdle(page);
  const stats = (await invoke("list_projects")) as Array<{ name: string; revision: number }>;
  expect(stats.find((s) => s.name === "Desktop exit gate")?.revision).toBeGreaterThan(1);

  // Parity capture: fixed queries through the local adapter (compared with hosted by the runner).
  if (process.env.SOLVOR_PARITY_OUT) {
    const cases = JSON.parse(process.env.SOLVOR_PARITY_CASES ?? "[]") as Array<Record<string, unknown>>;
    const out = [];
    for (const q of cases) out.push({ query: q, ids: ((await invoke("query_features", { query: q })) as { ids: number[] }).ids });
    const elev = (await invoke("sample_elevation", { points: [[4.3571, 52.0116], [4.33, 52.03]] })) as Array<{ elevationM: number | null }>;
    writeFileSync(process.env.SOLVOR_PARITY_OUT, JSON.stringify({ queries: out, elevation: elev.map((e) => e.elevationM) }));
  }
});
