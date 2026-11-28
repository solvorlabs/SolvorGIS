/**
 * Release gate: desktop budgets in the real app (WebView2 over CDP), started by tests/gates/release/budgets.py
 * with networking blocked and a fresh workspace. Writes SOLVOR_BUDGETS_OUT (JSON):
 * - memory with a project open in 2D, after 3D, and after leaving 3D (private bytes, all processes);
 * - frame durations during a scripted pan and zoom trace (requestAnimationFrame deltas), long tasks;
 * - identify latency (click → popup) and warm place lookup latency, 20 repetitions each.
 */
import { writeFileSync } from "node:fs";
import { type Browser, type Page, chromium, expect, test } from "@playwright/test";
import { MAP, waitMapIdle } from "./helpers";

const CDP = process.env.SOLVOR_DESKTOP_CDP ?? "http://127.0.0.1:9333";
const OUT = process.env.SOLVOR_BUDGETS_OUT ?? "budgets-desktop.json";
type TauriWindow = { __TAURI_INTERNALS__: { invoke(cmd: string, args?: unknown): Promise<unknown> } };

let browser: Browser;
let page: Page;
const facts: Record<string, unknown> = {};

test.describe.configure({ mode: "serial" });

// Each test attaches and detaches: the app samples its memory while no debugger is attached.
test.beforeEach(async () => {
  browser = await chromium.connectOverCDP(CDP);
  const ctx = browser.contexts()[0];
  page = ctx?.pages().find((p) => !p.url().startsWith("devtools")) as Page;
});
test.afterEach(async () => {
  writeFileSync(OUT, JSON.stringify(facts, null, 1));
  await browser?.close();
});

const invoke = <T,>(cmd: string, args?: unknown) => page.evaluate(([c, a]) => (window as unknown as TauriWindow).__TAURI_INTERNALS__.invoke(c as string, a), [cmd, args] as const) as Promise<T>;
const privateMiB = async () => {
  const m = await invoke<{ total_private_bytes: number }>("sample_memory");
  return Math.round((m.total_private_bytes / 1048576) * 10) / 10;
};
const p = (xs: number[], q: number) => {
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.ceil(q * s.length) - 1)] ?? 0;
};
const stats = (xs: number[]) => ({ n: xs.length, p50: p(xs, 0.5), p95: p(xs, 0.95), max: Math.max(...xs) });

/** rAF frame deltas and long tasks while `run` drives the map. */
async function frames(run: () => Promise<void>) {
  await page.evaluate(() => {
    const w = window as unknown as { __fr: number[]; __lt: number[]; __on: boolean };
    w.__fr = [];
    w.__lt = [];
    w.__on = true;
    let last = performance.now();
    const tick = (t: number) => {
      w.__fr.push(t - last);
      last = t;
      if (w.__on) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
    try {
      new PerformanceObserver((l) => l.getEntries().forEach((e) => w.__lt.push(e.duration))).observe({ type: "longtask", buffered: false });
    } catch {
      // Long task timing not available.
    }
  });
  await run();
  return page.evaluate(() => {
    const w = window as unknown as { __fr: number[]; __lt: number[]; __on: boolean };
    w.__on = false;
    return { frames: w.__fr.slice(2), longTasks: w.__lt };
  });
}

test("start-up to a 2D project: memory, frames, identify and lookup", async () => {
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible({ timeout: 60_000 });
  facts.memoryPickerMiB = await privateMiB();
  const t0 = Date.now();
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await waitMapIdle(page, 60_000);
  facts.openExampleMs = Date.now() - t0;
  await page.waitForTimeout(3000);
  facts.memory2dMiB = await privateMiB();

  // Pan and zoom trace after tiles are warm (the plan measures after warm-up).
  const map = () => page.locator(MAP);
  const drive = async () => {
    await map().evaluate(async (el) => {
      const m = (el as unknown as { __map: { panBy(o: [number, number], a: { duration: number }): void; zoomTo(z: number, a: { duration: number }): void; getZoom(): number; once(e: string, f: () => void): void } }).__map;
      const wait = () => new Promise<void>((r) => m.once("moveend", () => r()));
      for (const d of [[300, 0], [0, 200], [-300, 0], [0, -200]] as Array<[number, number]>) {
        m.panBy(d, { duration: 800 });
        await wait();
      }
      const z = m.getZoom();
      m.zoomTo(z + 1, { duration: 800 });
      await wait();
      m.zoomTo(z, { duration: 800 });
      await wait();
    });
  };
  await drive(); // warm the tiles along the trace
  await waitMapIdle(page);
  const f2 = await frames(drive);
  facts.frames2d = { ...stats(f2.frames), longTasksOver150: f2.longTasks.filter((x) => x > 150).length };

  // Identify: click the map centre, time until the popup shows, 20 times.
  const box = await map().boundingBox();
  if (!box) throw new Error("no map");
  const ident: number[] = [];
  for (let i = 0; i < 20; i++) {
    const x = box.x + box.width * (0.35 + 0.3 * ((i * 37) % 10) / 10);
    const y = box.y + box.height * (0.35 + 0.3 * ((i * 53) % 10) / 10);
    const t = Date.now();
    await page.mouse.click(x, y);
    await page.locator(".maplibregl-popup, [data-testid=feature-popup], [data-testid=identify-empty]").first().waitFor({ state: "visible", timeout: 10_000 });
    ident.push(Date.now() - t);
    await page.keyboard.press("Escape");
  }
  facts.identifyMs = stats(ident);

  // Warm place lookup through the local search index, 20 times.
  const look: number[] = [];
  for (let i = 0; i < 21; i++) {
    const q = ["Markt", "Oude Delft", "Station", "Prinsenhof", "Voldersgracht"][i % 5];
    const t = Date.now();
    await invoke("location_search", { body: { q, limit: 8 } });
    if (i > 0) look.push(Date.now() - t); // the first query warms the index
  }
  facts.lookupMs = stats(look);

  // Memory with the project open in 2D, sampled by the app after this test detaches.
  await invoke("app_ready", { stage: "project2d", delayMs: 6000 });
});

test("3D and back: frames, then memory in 3D and after leaving it (detached samples)", async () => {
  await page.waitForTimeout(9000); // the 2D sample is taken while detached
  await page.locator(".nav-btn", { hasText: "Terrain" }).click();
  const toggle3d = page.getByTestId("view3d-toggle");
  test.skip(!(await toggle3d.isEnabled()), "no elevation source for 3D");
  await toggle3d.check();
  await waitMapIdle(page, 60_000);
  await page.waitForTimeout(2000);
  const map = () => page.locator(MAP);
  const f3 = await frames(async () => {
    await map().evaluate(async (el) => {
      const m = (el as unknown as { __map: { easeTo(o: Record<string, number>): void; getBearing(): number; once(e: string, f: () => void): void } }).__map;
      const wait = () => new Promise<void>((r) => m.once("moveend", () => r()));
      for (const b of [30, 60, 30, 0]) {
        m.easeTo({ bearing: b, pitch: 55, duration: 800 });
        await wait();
      }
    });
  });
  facts.frames3d = { ...stats(f3.frames), longTasksOver150: f3.longTasks.filter((x) => x > 150).length };
  await invoke("app_ready", { stage: "project3d", delayMs: 6000 });
});

test("after leaving 3D: memory returns towards the 2D baseline", async () => {
  await page.waitForTimeout(9000); // the 3D sample is taken while detached
  const toggle3d = page.getByTestId("view3d-toggle");
  // The Terrain panel is still open from the previous test (its button toggles the panel).
  if (!(await toggle3d.isVisible())) await page.locator(".nav-btn", { hasText: "Terrain" }).click();
  if (await toggle3d.isChecked()) await toggle3d.uncheck();
  await waitMapIdle(page);
  await invoke("app_ready", { stage: "after3d", delayMs: 15000 });
});
