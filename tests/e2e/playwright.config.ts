import { defineConfig } from "@playwright/test";

/**
 * Workflow tests (Phase 1: web / desktop; Phase 2: web-phase2 / desktop-phase2).
 *  - web:     hosted app served by solvor-web-api (SOLVOR_WEB_URL, default http://127.0.0.1:8787)
 *  - desktop: the real Tauri/WebView2 app over CDP (SOLVOR_DESKTOP_CDP), started by
 *             tests/phase1/exit_gate.py with networking blocked and a fresh workspace.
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
    channel: "msedge",
    baseURL: process.env.SOLVOR_WEB_URL ?? "http://127.0.0.1:8787",
    viewport: { width: 1440, height: 900 },
    screenshot: "only-on-failure",
    trace: "retain-on-failure",
    // A stuck action fails with its own message instead of running into the test timeout.
    actionTimeout: 30_000,
  },
  projects: [
    { name: "web", testMatch: /(^|[/\\])web\.spec\.ts$/ },
    { name: "desktop", testMatch: /(^|[/\\])desktop\.spec\.ts$/ },
    // Phase 2 (tests/phase2/exit_gate.py)
    { name: "web-phase2", testMatch: /phase2-web\.spec\.ts$/ },
    { name: "desktop-phase2", testMatch: /phase2-desktop\.spec\.ts$/ },
    // Phase 3 (tests/phase3/exit_gate.py)
    { name: "web-phase3", testMatch: /phase3-web\.spec\.ts$/ },
    { name: "desktop-phase3", testMatch: /phase3-desktop\.spec\.ts$/ },
    // Phase 4 (tests/phase4/exit_gate.py)
    { name: "web-phase4", testMatch: /phase4-web\.spec\.ts$/ },
    { name: "desktop-phase4", testMatch: /phase4-desktop\.spec\.ts$/ },
    // Phase 5 (tests/phase5/exit_gate.py)
    { name: "web-phase5", testMatch: /phase5-web\.spec\.ts$/ },
    { name: "desktop-phase5", testMatch: /phase5-desktop\.spec\.ts$/ },
    // Phase 6 (tests/phase6/exit_gate.py)
    { name: "web-phase6", testMatch: /phase6-web\.spec\.ts$/ },
    { name: "desktop-phase6", testMatch: /phase6-desktop\.spec\.ts$/ },
    // Phase 7 (tests/phase7/exit_gate.py)
    { name: "web-phase7", testMatch: /phase7-web\.spec\.ts$/ },
    { name: "desktop-phase7", testMatch: /phase7-desktop\.spec\.ts$/ },
    { name: "readers-phase7", testMatch: /phase7-readers\.spec\.ts$/ },
  ],
});
