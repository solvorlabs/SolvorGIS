/**
 * Hosted web, cartography gate (comparison, cartography, charts and print). Started by
 * tests/gates/cartography/gate.py with SOLVOR_CARTOGRAPHY_OUT (facts) and SOLVOR_CARTOGRAPHY_DIR (downloaded files).
 */
import { mkdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { type Page, expect, test } from "@playwright/test";
import { randomCredentials, waitMapIdle } from "./helpers";
import { type Adapter, ROOT, chartFilter, comparison, printAndExport, record, styleEditor } from "./cartography-shared";

test.describe.configure({ mode: "serial" });

const OUT_DIR = process.env.SOLVOR_CARTOGRAPHY_DIR ?? path.join(ROOT, "tests", "proof-output", "cartography");
const owner = randomCredentials();
let projectUrl = "";
let projectId = "";

async function call<T>(page: Page, method: string, url: string, data?: unknown): Promise<T> {
  const r = await page.request.fetch(url, { method, data, headers: { "X-Solvor-Request": "1" } });
  expect(r.ok(), `${method} ${url}: ${r.status()} ${await r.text()}`).toBe(true);
  return (await r.json()) as T;
}

function adapter(page: Page): Adapter {
  const P = () => `/api/v1/projects/${projectId}`;
  return {
    target: "web",
    projectId: () => projectId,
    async importFile(file) {
      const up = await page.request.post("/api/v1/uploads", {
        headers: { "X-Solvor-Request": "1" },
        multipart: { files: { name: path.basename(file), mimeType: "application/octet-stream", buffer: readFileSync(file) } },
      });
      expect(up.ok(), await up.text()).toBe(true);
      const u = (await up.json()) as { uploadId: string; report: { rasters: Array<{ key: string }>; layers: Array<{ key: string }> } };
      const key = u.report.rasters[0]?.key ?? u.report.layers[0]?.key;
      const r = await call<{ dataset: { id: string; name: string } }>(page, "POST", `${P()}/datasets/import`, { uploadId: u.uploadId, key });
      return r.dataset;
    },
    getDoc: async () => {
      const r = await call<{ revision: number; document: Record<string, unknown> }>(page, "GET", P());
      return { revision: r.revision, document: r.document as never };
    },
    async saveDoc(document, baseRevision) {
      await call(page, "PUT", P(), { document, baseRevision });
    },
    async reopen() {
      await page.goto(projectUrl);
      await waitMapIdle(page, 60_000);
    },
    aggregate: (source, req) => call(page, "POST", `${P()}/cartography/aggregate`, { source, ...req }),
    async captureFile(p, action, label) {
      const [dl] = await Promise.all([p.waitForEvent("download", { timeout: 120_000 }), action()]);
      const f = path.join(OUT_DIR, `web-${label}-${dl.suggestedFilename()}`);
      await dl.saveAs(f);
      return f;
    },
  };
}

test("linked imagery comparison, a chart filters the map, styles, print and every export format (hosted)", async ({ page }) => {
  test.setTimeout(900_000);
  mkdirSync(OUT_DIR, { recursive: true });
  await page.goto("/");
  await page.getByRole("button", { name: /Create an account/ }).click();
  await page.getByLabel("Email").fill(owner.email);
  await page.getByLabel(/^Password/).fill(owner.password);
  await page.getByRole("button", { name: "Create account" }).click();
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await expect(page).toHaveURL(/\/p\/project_/);
  projectUrl = page.url();
  projectId = projectUrl.split("/p/")[1] ?? "";
  await waitMapIdle(page, 60_000);
  const a = adapter(page);
  await comparison(a, page, { narrow: true });
  await chartFilter(a, page);
  await styleEditor(a, page);
  await printAndExport(a, page);
  // The same export through the API, with the saved document (the gate compares the digests
  // with the desktop's for the same inputs).
  const api = await page.request.post(`/api/v1/projects/${projectId}/layouts/layout-a4/export`, { data: { format: "png", dpi: 100 }, headers: { "X-Solvor-Request": "1" } });
  expect(api.ok(), await api.text()).toBe(true);
  record("web", { apiExport: JSON.parse(api.headers()["x-solvor-export"] ?? "{}"), projectId });
});
