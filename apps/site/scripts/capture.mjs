// Capture the website's screenshots from the real web app (hosted API on 127.0.0.1:8787).
//   node apps/site/scripts/capture.mjs [--only workspace,directions,...]
// Writes apps/site/public/screens/*.png at 1600 × 1000.
import { chromium } from "@playwright/test";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const OUT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "public", "screens");
mkdirSync(OUT, { recursive: true });
const BASE = process.env.SOLVOR_WEB_URL ?? "http://127.0.0.1:8787";
const only = (process.argv.find((a) => a.startsWith("--only=")) ?? "").slice(7).split(",").filter(Boolean);
const want = (n) => !only.length || only.includes(n);

const browser = await chromium.launch({ channel: "msedge" });
const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 1, colorScheme: "light" });
const page = await ctx.newPage();
await page.addInitScript(() => {
  localStorage.setItem("solvor.tour.hidden", "1");
  // Show the app as a person sees it: automated browsers get the offline test-session behaviour.
  Object.defineProperty(navigator, "webdriver", { get: () => false });
});

const idle = async (ms = 60_000) => {
  await page.waitForFunction(() => {
    const m = document.querySelector('[data-testid="map"]')?.__map;
    return m && m.loaded() && m.areTilesLoaded() && !m.isMoving();
  }, null, { timeout: ms }).catch(() => undefined);
  await page.waitForTimeout(800);
};
const shot = async (name) => {
  // First-use tips can appear late; none belong in a screenshot.
  for (const b of await page.getByRole("button", { name: "Dismiss" }).all()) await b.click().catch(() => undefined);
  await page.mouse.move(1590, 990);
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(OUT, `${name}.png`) });
  console.log("saved", name);
};
const command = async (label) => {
  const box = page.getByLabel(/^Search places, addresses, coordinates/);
  await box.fill(label);
  await page.getByRole("option", { name: label }).first().dispatchEvent("mousedown");
  await page.waitForTimeout(500);
};
const map = () => page.locator('[data-testid="map"]');

// Account and example project.
await page.goto(BASE);
await page.getByRole("button", { name: /Create an account/ }).click();
await page.getByLabel("Email").fill(`screens-${Date.now()}@example.test`);
await page.getByLabel(/^Password/).fill(`Pw-${Math.random().toString(36).slice(2)}-${Date.now()}`);
await page.getByRole("button", { name: "Create account" }).click();
await page.getByRole("button", { name: /Open the example project/ }).click();
await page.waitForURL(/\/p\/project_/);
await idle();
const projectUrl = page.url();
// The first-use tip would cover the map in every shot.
await page.getByRole("button", { name: "Dismiss" }).first().click().catch(() => undefined);

if (want("workspace")) {
  await map().evaluate((el) => el.__map.jumpTo({ center: [4.3585, 52.0119], zoom: 16.2, bearing: 0, pitch: 0 }));
  await idle();
  await page.locator(".nav-btn", { hasText: "Analyze" }).click();
  await page.waitForTimeout(800);
  await shot("workspace");
  await page.getByRole("button", { name: "Close panel" }).first().click();
}

if (want("terrain")) {
  await map().evaluate((el) => el.__map.jumpTo({ center: [4.3577, 52.0117], zoom: 16.4 }));
  await page.locator(".nav-btn", { hasText: "Terrain" }).click();
  await page.getByTestId("view3d-toggle").check();
  await page.waitForTimeout(1500);
  await map().evaluate((el) => el.__map.easeTo({ pitch: 60, bearing: -28, duration: 0 }));
  await idle();
  await shot("terrain");
  await page.getByTestId("view3d-toggle").uncheck();
  await page.getByRole("button", { name: "Close panel" }).first().click();
  await idle();
}

if (want("imagery")) {
  await page.goto(projectUrl);
  await idle();
  await map().evaluate((el) => el.__map.jumpTo({ center: [4.3571, 52.0116], zoom: 13.8, bearing: 0, pitch: 0 }));
  await page.getByTestId("open-compare").click();
  await page.waitForTimeout(800);
  await page.getByLabel("Split view").check();
  await page.waitForTimeout(1200);
  const right = page.getByLabel(/Right pane basemap|basemap/i).last();
  if (await right.isVisible().catch(() => false)) await right.selectOption({ label: "Satellite" }).catch(() => undefined);
  await idle();
  await page.waitForTimeout(2500);
  await shot("imagery");
  // Split view is saved with the project; turn it off so later shots show one map.
  await page.getByLabel("Split view").uncheck();
  await page.waitForTimeout(1500);
  await page.getByTestId("open-compare").click();
}

if (want("print")) {
  await page.goto(projectUrl);
  await idle();
  await page.getByTestId("open-print").click();
  await page.waitForTimeout(1200);
  const add = page.getByRole("button", { name: /New layout|Add layout|Create layout/ }).first();
  if (await add.isVisible().catch(() => false)) await add.click();
  await page.waitForTimeout(6000);
  await shot("print");
}

if (want("directions")) {
  await page.goto(projectUrl);
  await idle();
  const box = page.getByLabel(/^Search places, addresses, coordinates/);
  await box.fill("Stadhuis Delft");
  const dirTo = page.getByRole("option", { name: "Directions to Stadhuis Delft" });
  await dirTo.waitFor({ timeout: 20_000 });
  await dirTo.dispatchEvent("mousedown");
  const panel = page.getByTestId("directions-panel");
  await panel.getByTestId("stop-0").getByRole("textbox").fill("52.0067, 4.3563");
  const sug = panel.getByTestId("stop-0").getByRole("option").first();
  await sug.waitFor({ timeout: 15_000 });
  await sug.dispatchEvent("mousedown");
  await panel.getByRole("button", { name: "Route", exact: true }).click();
  await panel.getByTestId("route-result").waitFor({ timeout: 60_000 });
  await panel.getByLabel("Minutes").fill("5, 10");
  await panel.getByRole("button", { name: "Find reachable area" }).click();
  await panel.getByTestId("reach-population-row").nth(1).waitFor({ timeout: 180_000 });
  // Show the catchment's shape: zoom out, and let the map show through it.
  await page.locator('[aria-label="Layers"] input[type=range]').first().fill("35").catch(() => undefined);
  await map().evaluate((el) => el.__map.jumpTo({ center: [4.362, 52.008], zoom: 12.9 }));
  await panel.getByTestId("reach-population-row").first().scrollIntoViewIfNeeded();
  await idle();
  await shot("directions");
  await page.getByRole("button", { name: "Close panel" }).first().click();
}

if (want("anywhere")) {
  await page.goto(BASE);
  await page.getByTestId("new-blank").waitFor({ timeout: 30_000 });
  await page.waitForTimeout(1000);
  await page.getByTestId("new-blank").click();
  await page.getByTestId("start-where-search").fill("Jaipur");
  await page.locator(".start-where-place").first().waitFor({ timeout: 20_000 });
  await page.locator(".start-where-place").first().click();
  await page.getByRole("button", { name: /^Create( project)?$/ }).click({ timeout: 3000 }).catch(() => undefined);
  await page.waitForURL(/\/p\/project_/);
  await idle();
  await map().evaluate((el) => el.__map.jumpTo({ center: [75.8235, 26.9239], zoom: 15 }));
  await idle();
  await page.locator(".nav-btn", { hasText: "Browse Data" }).click();
  await page.waitForTimeout(1500);
  const roads = page.locator('[data-testid=area-item][data-dataset="osm.roads"] [data-testid=area-get]');
  await roads.click();
  await page.waitForTimeout(2500);
  await shot("anywhere");
}

await browser.close();
