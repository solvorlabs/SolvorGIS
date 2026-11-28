/**
 * Release gate: hosted budgets, started by tests/gates/release/budgets.py against the hosted API. Each first
 * use runs in a fresh browser context (cold cache) on the benchmark network: 50 Mbps down and up,
 * 50 ms round trip (Chromium network emulation). Writes SOLVOR_BUDGETS_WEB_OUT (JSON):
 * - first use: navigation → map interactive (idle) with the example project, 20 cold runs;
 * - bytes transferred until then (tiles, style, glyphs, code), the streaming budget;
 * - hosted identify (feature query) and place lookup latency, end to end, 20 warm runs.
 */
import { writeFileSync } from "node:fs";
import { type BrowserContext, type Page, expect, test } from "@playwright/test";
import { randomCredentials, waitMapIdle } from "./helpers";

const OUT = process.env.SOLVOR_BUDGETS_WEB_OUT ?? "budgets-web.json";
const RUNS = Number(process.env.SOLVOR_BUDGET_RUNS ?? 20);
const creds = randomCredentials();
const facts: Record<string, unknown> = {};
const p = (xs: number[], q: number) => [...xs].sort((a, b) => a - b)[Math.min(xs.length - 1, Math.ceil(q * xs.length) - 1)] ?? 0;
const stats = (xs: number[]) => ({ n: xs.length, p50: p(xs, 0.5), p95: p(xs, 0.95), max: Math.max(...xs) });

async function throttle(page: Page) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Network.enable");
  await cdp.send("Network.setCacheDisabled", { cacheDisabled: true });
  await cdp.send("Network.emulateNetworkConditions", { offline: false, latency: 50, downloadThroughput: (50e6 / 8), uploadThroughput: (50e6 / 8) });
  let bytes = 0;
  cdp.on("Network.loadingFinished", (e: { encodedDataLength: number }) => {
    bytes += e.encodedDataLength;
  });
  return { bytes: () => bytes };
}

test.afterAll(() => writeFileSync(OUT, JSON.stringify(facts, null, 1)));

test("first use on the benchmark network, transfer and hosted query latency", async ({ browser, baseURL }) => {
  test.setTimeout(30 * 60_000);
  // One account and project; each run then starts cold in a fresh context with its session.
  const setup = await browser.newContext();
  const sp = await setup.newPage();
  await sp.goto("/");
  await sp.getByRole("button", { name: /Create an account/ }).click();
  await sp.getByLabel("Email").fill(creds.email);
  await sp.getByLabel(/^Password/).fill(creds.password);
  await sp.getByRole("button", { name: "Create account" }).click();
  await sp.getByRole("button", { name: /Open the example project/ }).click();
  await expect(sp).toHaveURL(/\/p\/project_/);
  const projectUrl = sp.url();
  await waitMapIdle(sp);
  const state = await setup.storageState();
  await setup.close();

  const firstUse: number[] = [];
  const transfer: number[] = [];
  for (let i = 0; i < RUNS; i++) {
    const ctx: BrowserContext = await browser.newContext({ storageState: state, viewport: { width: 1440, height: 900 } });
    const page = await ctx.newPage();
    const net = await throttle(page);
    const t0 = Date.now();
    await page.goto(projectUrl);
    await waitMapIdle(page, 60_000);
    firstUse.push(Date.now() - t0);
    transfer.push(net.bytes());
    await ctx.close();
  }
  facts.firstUseMs = stats(firstUse);
  facts.transferBytes = { ...stats(transfer), mib: Math.round((p(transfer, 0.95) / 1048576) * 100) / 100 };
  facts.network = { downMbps: 50, upMbps: 50, rttMs: 50, cache: "disabled (cold)" };

  // Hosted identify (exact feature query over a small box) and place lookup, end to end.
  const ctx = await browser.newContext({ storageState: state });
  const page = await ctx.newPage();
  await page.goto(projectUrl);
  await waitMapIdle(page);
  const pid = projectUrl.split("/").pop();
  const timed = (fn: string, arg: unknown) =>
    page.evaluate(
      async ([f, a]) => {
        const t = performance.now();
        const r = await fetch(f as string, { method: (a as { body?: unknown }).body ? "POST" : "GET", headers: { "Content-Type": "application/json", "X-Solvor-Request": "1" }, body: (a as { body?: unknown }).body ? JSON.stringify((a as { body: unknown }).body) : undefined });
        await r.text();
        return { ms: performance.now() - t, ok: r.ok };
      },
      [fn, arg] as const,
    );
  const ident: number[] = [];
  const look: number[] = [];
  for (let i = 0; i < 21; i++) {
    const x = 4.355 + (i % 5) * 0.001;
    const y = 52.010 + (i % 4) * 0.001;
    const q = await timed("/api/v1/query", { body: { datasetLogicalId: "osm.buildings", predicate: "intersects", geometry: { type: "Polygon", coordinates: [[[x, y], [x + 0.0002, y], [x + 0.0002, y + 0.0002], [x, y + 0.0002], [x, y]]] } } });
    const s = await timed(`/api/v1/projects/${pid}/location/search?q=${encodeURIComponent(["Markt", "Oude Delft", "Station", "Prinsenhof"][i % 4] ?? "Markt")}&limit=8`, {});
    expect(q.ok && s.ok).toBe(true);
    if (i > 0) {
      ident.push(q.ms);
      look.push(s.ms);
    }
  }
  facts.hostedIdentifyMs = stats(ident);
  facts.hostedLookupMs = stats(look);
  facts.baseURL = baseURL;
  await ctx.close();
});
