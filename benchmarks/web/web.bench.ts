/**
 * Web app benchmark (started by benchmarks/lib/web.py against a private server). Fixed network
 * profiles come from Chromium's network emulation, so the numbers do not depend on the machine's
 * own connection. Writes SOLVOR_BENCH_WEB_OUT (JSON):
 * - cold first load per network profile (fresh context, cache off): time to first byte, first
 *   contentful paint, map ready (idle), bytes and requests, JS heap and DOM size when ready;
 * - warm load (second visit, cache on, no throttling);
 * - frame times while the map pans and zooms (2D) and while it orbits in 3D;
 * - interaction latency: identify (click to popup), place search (typing to results),
 *   switching the basemap (click to map idle);
 * - JS heap after all of the above.
 */
import { writeFileSync } from "node:fs";
import { type BrowserContext, type CDPSession, type Page, test } from "@playwright/test";
import { randomCredentials, waitMapIdle } from "../../tests/e2e/helpers";

const OUT = process.env.SOLVOR_BENCH_WEB_OUT ?? "bench-web.json";
const RUNS = Number(process.env.SOLVOR_BENCH_RUNS ?? 5);
const out: Record<string, unknown> = {};
const pct = (xs: number[], q: number) => [...xs].sort((a, b) => a - b)[Math.min(xs.length - 1, Math.max(0, Math.ceil(q * xs.length) - 1))] ?? 0;
const r1 = (x: number) => Math.round(x * 10) / 10;
const stats = (xs: number[]) => ({ n: xs.length, min: r1(Math.min(...xs)), p50: r1(pct(xs, 0.5)), p95: r1(pct(xs, 0.95)), max: r1(Math.max(...xs)) });

const PROFILES = [
  { name: "local", latency: 0, down: 0, up: 0 },
  { name: "broadband (50 Mbps, 50 ms)", latency: 50, down: 50e6 / 8, up: 50e6 / 8 },
  { name: "slow 4G (1.6 Mbps, 150 ms)", latency: 150, down: 1.6e6 / 8, up: 0.75e6 / 8 },
];

async function network(page: Page, p: (typeof PROFILES)[number], cache: boolean) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Network.enable");
  await cdp.send("Network.setCacheDisabled", { cacheDisabled: !cache });
  if (p.latency || p.down) await cdp.send("Network.emulateNetworkConditions", { offline: false, latency: p.latency, downloadThroughput: p.down || -1, uploadThroughput: p.up || -1 });
  let bytes = 0;
  let requests = 0;
  cdp.on("Network.loadingFinished", (e: { encodedDataLength: number }) => {
    bytes += e.encodedDataLength;
    requests += 1;
  });
  await cdp.send("Performance.enable");
  return { cdp, bytes: () => bytes, requests: () => requests };
}

async function heap(cdp: CDPSession) {
  const { metrics } = await cdp.send("Performance.getMetrics");
  const m = Object.fromEntries(metrics.map((x: { name: string; value: number }) => [x.name, x.value]));
  return { jsHeapUsedMiB: r1(m.JSHeapUsedSize / 1048576), jsHeapTotalMiB: r1(m.JSHeapTotalSize / 1048576), domNodes: m.Nodes };
}

async function paints(page: Page) {
  return page.evaluate(() => {
    const nav = performance.getEntriesByType("navigation")[0] as PerformanceNavigationTiming | undefined;
    const fcp = performance.getEntriesByName("first-contentful-paint")[0];
    return { ttfbMs: nav ? nav.responseStart : null, fcpMs: fcp ? fcp.startTime : null, domContentLoadedMs: nav ? nav.domContentLoadedEventEnd : null };
  });
}

/** Frame intervals (ms) while `drive` runs, from requestAnimationFrame. */
async function frames(page: Page, drive: () => Promise<void>) {
  await page.evaluate(() => {
    const w = window as unknown as { __f: number[]; __run: boolean };
    w.__f = [];
    w.__run = true;
    let last = performance.now();
    const tick = (t: number) => {
      w.__f.push(t - last);
      last = t;
      if (w.__run) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
  await drive();
  const f = await page.evaluate(() => {
    const w = window as unknown as { __f: number[]; __run: boolean };
    w.__run = false;
    return w.__f.slice(2);
  });
  const total = f.reduce((s, x) => s + x, 0);
  return { frames: f.length, fps: r1((f.length / total) * 1000), frameMsP50: r1(pct(f, 0.5)), frameMsP95: r1(pct(f, 0.95)), framesOver50ms: f.filter((x) => x > 50).length };
}

const mapEval = (page: Page, js: string) => page.locator('[data-testid="map"]').evaluate((el, code) => new Function("m", code)((el as unknown as { __map: unknown }).__map), js);

test("web app benchmark", async ({ browser, baseURL }) => {
  test.setTimeout(60 * 60_000);
  const creds = randomCredentials();
  const setup = await browser.newContext();
  const sp = await setup.newPage();
  await sp.goto("/");
  await sp.getByRole("button", { name: /Create an account/ }).click();
  await sp.getByLabel("Email").fill(creds.email);
  await sp.getByLabel(/^Password/).fill(creds.password);
  await sp.getByRole("button", { name: "Create account" }).click();
  await sp.getByRole("button", { name: /Open the example project/ }).click();
  await sp.waitForURL(/\/p\/project_/);
  const projectUrl = sp.url();
  await waitMapIdle(sp, 120_000);
  const state = await setup.storageState();
  await setup.close();
  out.baseURL = baseURL;
  out.viewport = "1440 x 900";

  // Cold loads per network profile.
  const cold: Record<string, unknown> = {};
  for (const prof of PROFILES) {
    const ready: number[] = [], ttfb: number[] = [], fcp: number[] = [], bytes: number[] = [], reqs: number[] = [], heapMiB: number[] = [];
    let dom = 0;
    const runs = prof.name.startsWith("slow") ? Math.max(2, Math.ceil(RUNS / 2)) : RUNS;
    for (let i = 0; i < runs; i++) {
      const ctx: BrowserContext = await browser.newContext({ storageState: state, viewport: { width: 1440, height: 900 } });
      const page = await ctx.newPage();
      await page.addInitScript(() => localStorage.setItem("solvor.tour.hidden", "1"));
      const net = await network(page, prof, false);
      const t0 = Date.now();
      await page.goto(projectUrl);
      await waitMapIdle(page, 180_000);
      ready.push(Date.now() - t0);
      const p = await paints(page);
      if (p.ttfbMs !== null) ttfb.push(p.ttfbMs);
      if (p.fcpMs !== null) fcp.push(p.fcpMs);
      bytes.push(net.bytes() / 1048576);
      reqs.push(net.requests());
      const h = await heap(net.cdp);
      heapMiB.push(h.jsHeapUsedMiB);
      dom = h.domNodes;
      await ctx.close();
    }
    cold[prof.name] = { runs, mapReadyMs: stats(ready), ttfbMs: stats(ttfb), firstContentfulPaintMs: stats(fcp), transferMiB: stats(bytes),
      requests: stats(reqs), jsHeapUsedMiB: stats(heapMiB), domNodes: dom };
  }
  out.coldLoad = cold;

  // Warm load and interactions in one context (cache on, no throttling).
  const ctx = await browser.newContext({ storageState: state, viewport: { width: 1440, height: 900 } });
  const page = await ctx.newPage();
  await page.addInitScript(() => localStorage.setItem("solvor.tour.hidden", "1"));
  const net = await network(page, PROFILES[0], true);
  await page.goto(projectUrl);
  await waitMapIdle(page, 120_000);
  const warm: number[] = [];
  for (let i = 0; i < RUNS; i++) {
    const t0 = Date.now();
    await page.reload();
    await waitMapIdle(page, 120_000);
    warm.push(Date.now() - t0);
  }
  out.warmLoadMs = stats(warm);
  for (const b of await page.getByRole("button", { name: "Dismiss" }).all()) await b.click().catch(() => undefined);

  // Frame times: a scripted pan/zoom tour in 2D.
  await mapEval(page, "m.jumpTo({ center: [4.3571, 52.0116], zoom: 15, bearing: 0, pitch: 0 });");
  await waitMapIdle(page, 60_000);
  out.frames2d = await frames(page, async () => {
    for (const [lng, lat, z] of [[4.362, 52.014, 16.5], [4.350, 52.008, 15.2], [4.358, 52.012, 17.2], [4.3571, 52.0116, 14.5]]) {
      await mapEval(page, `m.easeTo({ center: [${lng}, ${lat}], zoom: ${z}, duration: 1500 });`);
      await page.waitForTimeout(1600);
    }
  });
  // Frame times in 3D: terrain and building extrusions, orbiting.
  await page.locator(".nav-btn", { hasText: "Terrain" }).first().click();
  await page.getByTestId("view3d-toggle").check();
  await mapEval(page, "m.jumpTo({ center: [4.3577, 52.0117], zoom: 16.2, pitch: 60, bearing: -20 });");
  await waitMapIdle(page, 90_000);
  out.frames3d = await frames(page, async () => {
    await mapEval(page, "m.easeTo({ bearing: 70, duration: 3000 });");
    await page.waitForTimeout(3100);
    await mapEval(page, "m.easeTo({ bearing: -40, zoom: 16.8, duration: 3000 });");
    await page.waitForTimeout(3100);
  });
  await page.getByTestId("view3d-toggle").uncheck();
  await mapEval(page, "m.jumpTo({ center: [4.3585, 52.0116], zoom: 17.2, pitch: 0, bearing: 0 });");
  await waitMapIdle(page, 60_000);

  // Identify: click a building, wait for its popup.
  const box = await page.locator('[data-testid="map"]').boundingBox();
  if (!box) throw new Error("the map is not visible");
  const pt = await mapEval(page, `const c = m.getCanvas(); const L = m.getStyle().layers.filter(l => l.id.startsWith("u-") && l.id.endsWith("-fill")).map(l => l.id);
    for (let gy = 0.4; gy <= 0.7; gy += 0.04) for (let gx = 0.35; gx <= 0.65; gx += 0.03) { const p = [c.clientWidth * gx, c.clientHeight * gy]; if (m.queryRenderedFeatures(p, { layers: L }).length) return p; }
    return [c.clientWidth / 2, c.clientHeight / 2];`) as [number, number];
  const ident: number[] = [];
  for (let i = 0; i < RUNS + 1; i++) {
    await page.keyboard.press("Escape");
    const t0 = Date.now();
    await page.mouse.click(box.x + pt[0], box.y + pt[1]);
    await page.getByTestId("feature-popup").waitFor({ timeout: 30_000 });
    if (i > 0) ident.push(Date.now() - t0);
  }
  out.identifyMs = stats(ident);
  await page.keyboard.press("Escape");

  // Place search: type a name, wait for a result.
  const search = page.getByLabel(/^Search places, addresses, coordinates/);
  const look: number[] = [];
  for (let i = 0; i < RUNS + 1; i++) {
    await search.fill("");
    const t0 = Date.now();
    await search.fill(i % 2 ? "Stadhuis" : "Markt");
    await page.getByRole("option").first().waitFor({ timeout: 30_000 });
    if (i > 0) look.push(Date.now() - t0);
  }
  out.searchMs = stats(look);
  await search.fill("");
  await page.keyboard.press("Escape");

  // Basemap switch: click to map idle.
  const basemap: number[] = [];
  for (const name of ["Terrain", "Street", "Terrain", "Street", "Terrain", "Street"]) {
    const t0 = Date.now();
    await page.locator("label.basemap", { hasText: name }).first().click();
    await page.waitForTimeout(100);
    await waitMapIdle(page, 60_000);
    basemap.push(Date.now() - t0);
  }
  out.basemapSwitchMs = stats(basemap.slice(1));
  out.afterInteractions = await heap(net.cdp);
  await ctx.close();
});

test.afterAll(() => writeFileSync(OUT, JSON.stringify(out, null, 1)));
