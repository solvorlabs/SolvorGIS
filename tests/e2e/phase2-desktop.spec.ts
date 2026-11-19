/**
 * Desktop (Tauri + WebView2), Phase 2 exit gate: install a hosted package by link, interrupt and
 * resume the download, then reopen and edit it with networking blocked. Driven by
 * tests/phase2/exit_gate.py, one app launch per tag:
 *   @pkg-start      picker → package link → download; pause/resume; the app is closed mid-download
 *   @pkg-resume     relaunch → same link → the download resumes from the kept bytes and installs
 *   @offline-edit   network blocked: open the installed project, edit / undo / redo / export the working copy
 *   @offline-reload network blocked, relaunch: edits persisted; the pinned public source is unchanged
 * Environment: SOLVOR_DESKTOP_CDP, SOLVOR_P2_LINK (package link, through the harness's throttling
 * proxy), SOLVOR_P2_EXPECT (facts from the web run), SOLVOR_P2_STATE (file shared between sessions).
 */
import { readFileSync, writeFileSync } from "node:fs";
import { type Browser, type Page, chromium, expect, test } from "@playwright/test";
import { waitMapIdle } from "./helpers";

const CDP = process.env.SOLVOR_DESKTOP_CDP ?? "http://127.0.0.1:9333";
const CANARY = "https://example.com/";
const LINK = process.env.SOLVOR_P2_LINK ?? "";
const EXPECT = JSON.parse(process.env.SOLVOR_P2_EXPECT ?? "{}") as { workingCopy?: string; editedName?: string; pinnedRevision?: string };
const STATE = process.env.SOLVOR_P2_STATE ?? "";

let browser: Browser;
let page: Page;
const requests: string[] = [];
const consoleErrors: string[] = [];
const failed: string[] = [];

test.beforeAll(async () => {
  browser = await chromium.connectOverCDP(CDP);
  const ctx = browser.contexts()[0];
  page = ctx?.pages().find((p) => !p.url().startsWith("devtools")) as Page;
  page.on("request", (r) => requests.push(r.url()));
  page.on("console", (m) => m.type() === "error" && consoleErrors.push(m.text().slice(0, 300)));
  page.on("requestfailed", (r) => failed.push(`${r.url().slice(0, 160)} ${r.failure()?.errorText ?? ""}`));
  await page.waitForLoadState("domcontentloaded");
});

// eslint-disable-next-line no-empty-pattern -- Playwright requires the fixtures argument to be destructured
test.afterEach(async ({}, info) => {
  if (info.status === info.expectedStatus) return;
  // CDP screenshots of WebView2 are blank: record what the page shows instead.
  const diag = await page
    .evaluate(() => ({
      text: document.body.innerText.slice(0, 1500),
      idle: document.querySelector('[data-testid="map"]')?.getAttribute("data-idle") ?? null,
    }))
    .catch((e: unknown) => ({ text: String(e), idle: null }));
  await info.attach("diagnostics", { body: JSON.stringify({ ...diag, consoleErrors: consoleErrors.slice(-20), failed: failed.slice(-20) }, null, 1), contentType: "application/json" });
  if (STATE) writeFileSync(`${STATE}.${info.title.split(" ")[0]?.replace("@", "")}.diag.json`, JSON.stringify({ ...diag, consoleErrors, failed: failed.slice(-50) }, null, 1));
});

test.afterAll(async () => {
  // Package downloads run in the app process, not the web view.
  // Online sessions may also reach the project's live service layers (SOLVOR_P2_ALLOW).
  const allow = (process.env.SOLVOR_P2_ALLOW ?? "").split(",").filter(Boolean);
  const external = requests.filter((u) => u !== CANARY && !allow.some((a) => u.startsWith(a)) && !/^(https?:\/\/(tauri|ipc|solvor)\.localhost|blob:|data:)/.test(u));
  expect(external, `external requests: ${external.slice(0, 5).join(", ")}`).toEqual([]);
  await browser?.close();
});

type TauriWindow = { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> } };
const invoke = (cmd: string, args?: unknown) => page.evaluate(([c, a]) => (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke(c as string, a), [cmd, args] as const);
const closeApp = () => invoke("plugin:window|close", { label: "main" }).catch(() => undefined);

const state = (): Record<string, unknown> => {
  try {
    return JSON.parse(readFileSync(STATE, "utf8")) as Record<string, unknown>;
  } catch {
    return {};
  }
};
const saveState = (v: Record<string, unknown>) => STATE && writeFileSync(STATE, JSON.stringify({ ...state(), ...v }, null, 1));

async function startDownload() {
  await expect(page.getByTestId("import-pack")).toBeVisible({ timeout: 30_000 });
  await page.getByTestId("import-pack").click();
  await page.getByLabel("Package link").fill(LINK);
  await page.getByTestId("picker-pack-download").click();
  return page.getByTestId("picker-pack-progress");
}
const attr = async (loc: ReturnType<Page["getByTestId"]>, name: string) => Number((await loc.getAttribute(name)) ?? "0");
const fraction = async (loc: ReturnType<Page["getByTestId"]>) => {
  const total = await attr(loc, "data-total");
  return total > 0 ? (await attr(loc, "data-done")) / total : 0;
};

const layerItem = (name: string) => page.locator(`li[aria-label="${name}"]`);
async function openTable(name: string) {
  await layerItem(name).getByRole("button", { name, exact: true }).first().click();
  await layerItem(name).getByTestId("open-table").click();
  return page.getByTestId("attribute-table");
}
const tableRevision = async (table: ReturnType<Page["getByTestId"]>) => Number(((await table.locator("h2").textContent()) ?? "").match(/revision (\d+)/)?.[1]);
const tableRows = async (table: ReturnType<Page["getByTestId"]>) => Number(((await table.locator("h2").textContent()) ?? "").match(/· ([\d,]+) rows/)?.[1]?.replace(/,/g, ""));
async function filterTable(table: ReturnType<Page["getByTestId"]>, expr: string) {
  await table.getByTestId("table-filter").fill(expr);
  await table.getByTestId("table-filter").press("Enter");
  await expect(table.locator("h2")).not.toContainText("…");
}

test("@pkg-start download a hosted package by link, pause and resume, then close the app mid-download", async () => {
  expect(LINK).toMatch(/\/api\/v1\/packages\//);
  const prog = await startDownload();
  await expect.poll(() => fraction(prog), { timeout: 60_000 }).toBeGreaterThan(0.1);
  await page.getByRole("button", { name: "Pause" }).click();
  await expect(prog).toHaveAttribute("data-state", "paused", { timeout: 20_000 });
  const pausedAt = await fraction(prog);
  await page.waitForTimeout(1500);
  expect(await fraction(prog)).toBe(pausedAt); // nothing moves while paused
  await page.getByRole("button", { name: "Resume" }).click();
  await expect.poll(() => fraction(prog), { timeout: 60_000 }).toBeGreaterThan(Math.max(0.3, pausedAt + 0.05));
  // Resuming continues from the kept bytes rather than from zero.
  expect(await fraction(prog)).toBeGreaterThan(pausedAt);
  await expect(prog).not.toHaveAttribute("data-state", "done");
  saveState({ interruptedAtFraction: await fraction(prog), interruptedAtBytes: await attr(prog, "data-done") });
  await closeApp(); // interruption: the process exits with the download in flight
});

test("@pkg-resume relaunch: the same link resumes from the kept bytes, verifies and installs the project", async () => {
  // The picker unmounts when it opens the installed project: record the progress element's
  // last attributes (the completion event carries the bytes kept from the interrupted attempt).
  await page.evaluate(() => {
    const w = window as unknown as { __pkg: Record<string, string> };
    w.__pkg = {};
    new MutationObserver(() => {
      const el = document.querySelector('[data-testid="picker-pack-progress"]');
      if (el) for (const k of ["data-state", "data-done", "data-total", "data-resumed", "data-reused"]) w.__pkg[k] = el.getAttribute(k) ?? "";
    }).observe(document.body, { subtree: true, childList: true, attributes: true });
  });
  await startDownload();
  await expect(page.getByTestId("map")).toBeVisible({ timeout: 180_000 }); // the picker opens the project when installed
  await waitMapIdle(page);
  const st = state();
  const last = await page.evaluate(() => (window as unknown as { __pkg: Record<string, string> }).__pkg);
  expect(last["data-state"]).toBe("done");
  // Kept = files finished before the interruption (reused) + the partial file (resumed by range).
  const resumed = Number(last["data-resumed"]);
  const kept = resumed + Number(last["data-reused"]);
  expect(kept).toBeGreaterThan(0);
  const packs = (await invoke("pkg_list")) as { packages: Array<{ name: string; projectId: string | null; bytes: number }> };
  expect(packs.packages.length).toBe(1);
  expect(packs.packages[0]?.projectId).toBeTruthy();
  await expect(page.getByLabel("Project name")).toHaveValue(/\(offline\)$/);
  if (EXPECT.workingCopy) await expect(layerItem(EXPECT.workingCopy)).toBeVisible();
  saveState({ projectName: await page.getByLabel("Project name").inputValue(), resumedBytes: resumed, keptBytes: kept, interruptedBefore: st.interruptedAtBytes ?? null });
  await closeApp();
});

test("@offline-edit network blocked: open the installed project, edit, undo, redo and export the working copy", async () => {
  await expect(page.getByText(/working offline from data on this device/)).toBeVisible({ timeout: 30_000 });
  const name = String(state().projectName ?? "");
  await page.getByRole("button", { name, exact: true }).click();
  await waitMapIdle(page);
  const copy = EXPECT.workingCopy ?? "";
  const table = await openTable(copy);
  // The hosted edit came with the package.
  await filterTable(table, `"name" = '${EXPECT.editedName ?? "Phase 2 edit"}'`);
  expect(await tableRows(table)).toBe(1);
  await table.getByRole("button", { name: "Clear filter" }).click();

  const r0 = await tableRevision(table);
  const row = table.locator("tbody tr").nth(1);
  const fid = Number(await row.locator("td").nth(1).textContent());
  await row.locator('td[data-field="name"]').dblclick();
  await table.getByLabel(`Edit name of ${fid}`).fill("Offline edit");
  await table.getByLabel(`Edit name of ${fid}`).press("Enter");
  await expect(row.locator('td[data-field="name"]')).toHaveText("Offline edit");
  await expect(table.locator("h2")).toContainText(`revision ${r0 + 1}`);
  await table.getByTestId("table-undo").click();
  await expect(row.locator('td[data-field="name"]')).not.toHaveText("Offline edit");
  await table.getByTestId("table-redo").click();
  await expect(row.locator('td[data-field="name"]')).toHaveText("Offline edit");
  const r1 = await tableRevision(table);
  expect(r1).toBe(r0 + 3);

  // Export to a GeoPackage (the harness reads it back with GDAL).
  await layerItem(copy).getByTestId("open-details").click();
  const details = page.getByTestId("details-panel");
  await details.getByLabel("Export format").selectOption("gpkg");
  await details.getByTestId("export").click();
  await expect(details.getByTestId("details-message")).toContainText(/^Saved .*\.gpkg/);
  const exported = ((await details.getByTestId("details-message").textContent()) ?? "").replace(/^Saved /, "").replace(/ \(.*\)$/, "");

  // Services are unavailable offline, and say so.
  await page.getByRole("button", { name: "Add Data" }).click();
  await expect(page.getByTestId("service-connect")).toContainText("Working offline: services are not available.");

  const canary = await page.evaluate((u) => fetch(u, { cache: "no-store" }).then(() => "reached", () => "blocked"), CANARY);
  expect(canary).toBe("blocked");
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
  saveState({ offlineFid: fid, offlineRevision: r1, offlineExport: exported });
  await closeApp();
});

test("@offline-reload relaunch offline: the edit and revision persisted; the pinned public source is unchanged", async () => {
  await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible({ timeout: 30_000 });
  const st = state();
  await page.getByRole("button", { name: String(st.projectName ?? ""), exact: true }).click();
  await waitMapIdle(page);
  const table = await openTable(EXPECT.workingCopy ?? "");
  await expect(table.locator("h2")).toContainText(`revision ${st.offlineRevision}`);
  await filterTable(table, `"name" = 'Offline edit'`);
  expect(await tableRows(table)).toBe(1);
  await page.keyboard.press("Escape");
  await table.getByRole("button", { name: "Close table" }).click();

  // Public layer: same pinned revision as on the hosted project; its data is the package's, read-only.
  await layerItem("Water bodies").getByRole("button", { name: "Water bodies", exact: true }).first().click();
  const pinned = page.getByLabel("Source").locator("dt", { hasText: "Revision" }).locator("xpath=following-sibling::dd");
  if (EXPECT.pinnedRevision) await expect(pinned).toHaveText(EXPECT.pinnedRevision);
  await expect(layerItem("Water bodies").getByTestId("start-editing")).toHaveCount(0);
  const project = (await invoke("list_projects")) as Array<{ name: string; revision: number }>;
  expect(project.find((p) => p.name === st.projectName)?.revision).toBeGreaterThan(1);
});
