import { defineConfig, devices } from "@playwright/test";

/**
 * Workflow tests (core: web / desktop; data: data-web / data-desktop).
 *  - web:     hosted app served by solvor-web-api (SOLVOR_WEB_URL, default http://127.0.0.1:8787)
 *  - desktop: the real Tauri/WebView2 app over CDP (SOLVOR_DESKTOP_CDP), started by
 *             tests/gates/core/gate.py with networking blocked and a fresh workspace.
 * Uses the system Microsoft Edge (no browser download).
 */
export default defineConfig({
  testDir: ".",
  timeout: 120_000,
  expect: { timeout: 20_000 },
  fullyParallel: false,
  workers: 1,
  reporter: [["list"], ["json", { outputFile: "../proof-output/e2e/results.json" }]],
  outputDir: "../proof-output/e2e/artifacts",
  use: {
    baseURL: process.env.SOLVOR_WEB_URL ?? "http://127.0.0.1:8787",
    viewport: { width: 1440, height: 900 },
    screenshot: "only-on-failure",
    trace: "retain-on-failure",
    // A stuck action fails with its own message instead of running into the test timeout.
    actionTimeout: 30_000,
  },
  // Chromium projects use the system Microsoft Edge unless they name another browser.
  projects: ([
    { name: "web", testMatch: /(^|[/\\])web\.spec\.ts$/ },
    { name: "desktop", testMatch: /(^|[/\\])desktop\.spec\.ts$/ },
    // Data gate (tests/gates/data/gate.py)
    { name: "data-web", testMatch: /data-web\.spec\.ts$/ },
    { name: "data-desktop", testMatch: /data-desktop\.spec\.ts$/ },
    // Analysis gate (tests/gates/analysis/gate.py)
    { name: "analysis-web", testMatch: /analysis-web\.spec\.ts$/ },
    { name: "analysis-desktop", testMatch: /analysis-desktop\.spec\.ts$/ },
    // Imagery gate (tests/gates/imagery/gate.py)
    { name: "imagery-web", testMatch: /imagery-web\.spec\.ts$/ },
    { name: "imagery-desktop", testMatch: /imagery-desktop\.spec\.ts$/ },
    // Terrain gate (tests/gates/terrain/gate.py)
    { name: "terrain-web", testMatch: /terrain-web\.spec\.ts$/ },
    { name: "terrain-desktop", testMatch: /terrain-desktop\.spec\.ts$/ },
    // Location gate (tests/gates/location/gate.py)
    { name: "location-web", testMatch: /location-web\.spec\.ts$/ },
    { name: "location-desktop", testMatch: /location-desktop\.spec\.ts$/ },
    // Cartography gate (tests/gates/cartography/gate.py)
    { name: "cartography-web", testMatch: /cartography-web\.spec\.ts$/ },
    { name: "cartography-desktop", testMatch: /cartography-desktop\.spec\.ts$/ },
    { name: "cartography-readers", testMatch: /cartography-readers\.spec\.ts$/ },
    // Release matrix (tests/gates/release/gate.py): every supported browser family, phones
    // with touch, and a high-DPI screen.
    { name: "matrix-edge", testMatch: /release-matrix\.spec\.ts$/, use: { channel: "msedge" } },
    { name: "matrix-chrome", testMatch: /release-matrix\.spec\.ts$/, use: { channel: "chrome" } },
    { name: "matrix-firefox", testMatch: /release-matrix\.spec\.ts$/, use: { browserName: "firefox" } },
    { name: "matrix-webkit", testMatch: /release-matrix\.spec\.ts$/, use: { browserName: "webkit" } },
    { name: "matrix-android", testMatch: /release-matrix\.spec\.ts$/, use: { ...devices["Pixel 7"], channel: "chrome" } },
    { name: "matrix-ios", testMatch: /release-matrix\.spec\.ts$/, use: { ...devices["iPhone 14"], browserName: "webkit" } },
    { name: "matrix-hidpi", testMatch: /release-matrix\.spec\.ts$/, use: { channel: "msedge", deviceScaleFactor: 2 } },
    // Release budgets: the desktop app over CDP, the hosted app under the benchmark network.
    { name: "budgets-desktop", testMatch: /release-budgets-desktop\.spec\.ts$/ },
    { name: "budgets-web", testMatch: /release-budgets-web\.spec\.ts$/ },
    // Release offline walkthrough on the installed app (tests/gates/release/walkthrough.py).
    { name: "walkthrough-desktop", testMatch: /release-walkthrough-desktop\.spec\.ts$/ },
  ] as Array<{ name: string; testMatch: RegExp; use?: Record<string, unknown> }>).map((p) => ({
    ...p,
    use: p.use?.browserName ? p.use : { channel: "msedge", ...(p.use ?? {}) },
  })),
});
