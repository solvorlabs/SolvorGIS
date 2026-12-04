import { defineConfig } from "@playwright/test";

/** Web benchmark (benchmarks/lib/web.py sets SOLVOR_WEB_URL to its private server). */
export default defineConfig({
  testDir: ".",
  testMatch: /\.bench\.ts$/,
  timeout: 60 * 60_000,
  workers: 1,
  reporter: [["list"]],
  outputDir: "../../.build/benchmarks/web-artifacts",
  use: {
    baseURL: process.env.SOLVOR_WEB_URL ?? "http://127.0.0.1:8797",
    // System Microsoft Edge on Windows (no browser download); Playwright's Chromium elsewhere.
    ...(process.platform === "win32" ? { channel: "msedge" } : {}),
    viewport: { width: 1440, height: 900 },
    trace: "off",
  },
});
