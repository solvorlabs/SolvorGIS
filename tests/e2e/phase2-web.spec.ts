/**
 * Hosted web, Phase 2: ING-01..06, EDIT-01..05 and OUT-05 through the real UI.
 * Started by tests/phase2/exit_gate.py, which provides:
 *   SOLVOR_FIXTURE_URL  services fixture server (WMS, WFS, OGC API, REST with ETag)
 *   SOLVOR_P2_SAMPLES   generated samples (shapefile without .prj, an unsupported file)
 *   SOLVOR_P2_OUT       JSON written here: package link and the working-copy facts the desktop sessions check
 */
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { type Page, expect, test } from "@playwright/test";
import { jumpTo, mapState, randomCredentials, waitMapIdle } from "./helpers";

test.describe.configure({ mode: "serial" });

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const FIXTURES = path.join(ROOT, "fixtures", "small");
const FX = process.env.SOLVOR_FIXTURE_URL ?? "http://127.0.0.1:8790";
const SAMPLES = process.env.SOLVOR_P2_SAMPLES ?? path.join(ROOT, "tests", "proof-output", "phase2", "samples");
const owner = randomCredentials();
let projectUrl = "";
const out: Record<string, unknown> = {};

async function signUp(page: Page) {
  await page.goto("/");
  await page.getByRole("button", { name: /Create an account/ }).click();
  await page.getByLabel("Email").fill(owner.email);
  await page.getByLabel(/^Password/).fill(owner.password);
  await page.getByRole("button", { name: "Create account" }).click();
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible();
}

async function signInAndOpen(page: Page) {
  await page.goto("/");
  await page.getByLabel("Email").fill(owner.email);
  await page.getByLabel(/^Password/).fill(owner.password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible();
  await page.goto(projectUrl);
  await waitMapIdle(page);
}

const layerItem = (page: Page, name: string) => page.locator(`li[aria-label="${name}"]`);

/** Open a layer's inspector in the layer tree (click its name). */
async function inspectLayer(page: Page, name: string) {
  await layerItem(page, name).getByRole("button", { name, exact: true }).first().click();
}

async function addDataPanel(page: Page) {
  await page.getByRole("button", { name: "Add Data" }).click();
  await expect(page.getByRole("region", { name: "Add data" })).toBeVisible();
}

/** Readable = a sentence for people: no stack traces, Rust/HTTP internals or raw JSON. */
function expectReadable(text: string | null) {
  expect(text ?? "").not.toMatch(/panicked|backtrace|at src\/|\{"|undefined|null|Error: Error/);
  expect((text ?? "").length).toBeGreaterThan(15);
}

test("ING-01: upload, review and import a CSV with a bad row; unsupported files and missing CRS recover readably", async ({ page }) => {
  await signUp(page);
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await expect(page).toHaveURL(/\/p\/project_/);
  projectUrl = page.url();
  await waitMapIdle(page);

  await addDataPanel(page);
  await page.getByTestId("file-input").setInputFiles(path.join(FIXTURES, "table", "coordinates.csv"));
  const item = page.getByTestId("import-item").first();
  await expect(item.getByTestId("probe-crs")).toHaveText("EPSG:4326 (assumed from lon/lat columns)");
  await page.getByTestId("import-run").click();
  await expect(item.getByTestId("import-result")).toContainText("Imported 4 of 5 · 1 skipped");
  await expect(item.getByTestId("import-result")).toContainText("1 issue(s)");
  await expect(layerItem(page, "coordinates")).toBeVisible();
  await waitMapIdle(page);
  expect((await mapState(page)).sources.some((l) => l.startsWith("ud-"))).toBe(true);

  // An unsupported file: the probe says so in a sentence, nothing is imported.
  await page.getByRole("button", { name: "Done" }).click().catch(() => undefined);
  await page.getByTestId("file-input").setInputFiles({ name: "notes.docx", mimeType: "application/octet-stream", buffer: Buffer.from("PK\u0003\u0004 this is not a spatial file") });
  const perr = page.getByTestId("probe-error");
  await expect(perr).toBeVisible();
  await expect(perr).toContainText("notes.docx");
  expectReadable(await perr.textContent());

  // A Shapefile without .prj: the import asks for the CRS; entering it recovers.
  await page.getByTestId("file-input").setInputFiles(path.join(SAMPLES, "noprj.zip"));
  const shp = page.getByTestId("import-item").first();
  await expect(shp.getByTestId("probe-crs")).toHaveText("unknown");
  await page.getByTestId("import-run").click();
  await expect(shp.getByTestId("import-error")).toContainText(/coordinate reference system .* is unknown/);
  expectReadable(await shp.getByTestId("import-error").textContent());
  await shp.getByLabel("Coordinate reference system").fill("EPSG:28992");
  await page.getByTestId("import-run").click();
  await expect(shp.getByTestId("import-result")).toContainText(/Imported [\d,]+ of [\d,]+/);
  await page.getByRole("button", { name: "Done" }).click().catch(() => undefined);
});

test("ING-02: drag-and-drop import: files dropped on Add data are probed and imported like chosen ones", async ({ page }) => {
  await signInAndOpen(page);
  await addDataPanel(page);
  // A real drop event carrying a GeoJSON file, as the browser sends when a file is dragged in.
  const dt = await page.evaluateHandle(() => {
    const d = new DataTransfer();
    const fc = {
      type: "FeatureCollection",
      features: [
        { type: "Feature", properties: { name: "Dropped A" }, geometry: { type: "Point", coordinates: [4.358, 52.012] } },
        { type: "Feature", properties: { name: "Dropped B" }, geometry: { type: "Point", coordinates: [4.361, 52.009] } },
      ],
    };
    d.items.add(new File([JSON.stringify(fc)], "dropped-points.geojson", { type: "application/geo+json" }));
    return d;
  });
  await page.getByTestId("dropzone").dispatchEvent("dragover", { dataTransfer: dt });
  await page.getByTestId("dropzone").dispatchEvent("drop", { dataTransfer: dt });
  const item = page.getByTestId("import-item").first();
  await expect(item).toContainText("dropped-points");
  await expect(item.getByTestId("probe-crs")).toContainText("EPSG:4326");
  await page.getByTestId("import-run").click();
  await expect(item.getByTestId("import-result")).toContainText("Imported 2 of 2");
  await expect(layerItem(page, "dropped-points")).toBeVisible();
  await page.getByRole("button", { name: "Done" }).click().catch(() => undefined);
});

test("ING-02..05: WMS live layer, WFS and OGC API snapshots, REST refresh with ETag; unsupported service and CRS are readable", async ({ page }) => {
  // The fixture feed starts from its three stations (state is per server process).
  await page.request.post(`${FX}/_admin/rest`, {
    data: {
      items: [
        { station_id: "NL01", name: "Delft", lat: 52.0116, lon: 4.3571, temp: 11.5 },
        { station_id: "NL02", name: "Rotterdam", lat: 51.9225, lon: 4.4792, temp: 12.1 },
        { station_id: "NL03", name: "Den Haag", lat: 52.0705, lon: 4.3007, temp: 10.8 },
      ],
    },
  });
  await signInAndOpen(page);
  await addDataPanel(page);
  const svc = page.getByTestId("service-connect");
  const msg = svc.getByTestId("service-message");

  // WMS: the layer offered in Web Mercator is added live …
  await svc.getByLabel("Service type").selectOption("wms");
  await svc.getByLabel("Service address").fill(`${FX}/wms`);
  await svc.getByTestId("service-connect-btn").click();
  await svc.getByLabel("Service layer").selectOption("dem");
  await svc.getByTestId("service-add").click();
  await expect(msg).toHaveText("Added to the map.");
  await waitMapIdle(page);
  expect((await mapState(page)).sources.some((l) => l.startsWith("svc-"))).toBe(true);
  // … and one that is not refuses with the reason and what to do.
  await svc.getByTestId("service-connect-btn").click();
  await svc.getByLabel("Service layer").selectOption("rd_only");
  await svc.getByTestId("service-add").click();
  await expect(msg).toContainText("Web Mercator");
  expectReadable(await msg.textContent());

  // Unsupported service: a REST feed addressed as WFS.
  await svc.getByLabel("Service type").selectOption("wfs");
  await svc.getByLabel("Service address").fill(`${FX}/rest/stations`);
  await svc.getByTestId("service-connect-btn").click();
  await expect(msg).toBeVisible();
  expectReadable(await msg.textContent());

  // WFS snapshot (paged, 2,500 features).
  await svc.getByLabel("Service address").fill(`${FX}/wfs`);
  await svc.getByTestId("service-connect-btn").click();
  await svc.getByLabel("Service layer").selectOption("solvor:points");
  await svc.getByLabel("New layer name").fill("WFS points");
  await svc.getByTestId("service-add").click();
  await expect(msg).toHaveText("Added WFS points (2,500 features).", { timeout: 60_000 });

  // OGC API Features snapshot (next links).
  await svc.getByLabel("Service type").selectOption("ogcapi");
  await svc.getByLabel("Service address").fill(`${FX}/ogcapi`);
  await svc.getByTestId("service-connect-btn").click();
  await svc.getByLabel("New layer name").fill("OGC points");
  await svc.getByTestId("service-add").click();
  await expect(msg).toHaveText("Added OGC points (2,500 features).", { timeout: 60_000 });

  // REST feed snapshot, then refresh: unchanged upstream → kept; changed → new revision.
  await svc.getByLabel("Service type").selectOption("rest");
  await svc.getByLabel("Service address").fill(`${FX}/rest/stations`);
  await svc.getByTestId("service-connect-btn").click();
  await expect(svc).toContainText("3 records");
  await svc.getByLabel("New layer name").fill("Stations");
  await svc.getByTestId("service-add").click();
  await expect(msg).toHaveText("Added Stations (3 features).");
  await inspectLayer(page, "Stations");
  await layerItem(page, "Stations").getByTestId("open-details").click();
  const details = page.getByTestId("details-panel");
  const revision = async () => Number((await details.getByTestId("details-revision").textContent()) ?? "0");
  const r0 = await revision();
  await page.request.post(`${FX}/_admin/rest`, {
    data: { items: [{ station_id: "NL01", name: "Delft", lat: 52.0116, lon: 4.3571, temp: 13 }, { station_id: "NL04", name: "Leiden", lat: 52.16, lon: 4.49, temp: 9.5 }] },
  });
  // The first refresh may be rate limited (30 s after the snapshot); the message says when to retry.
  await expect(async () => {
    await details.getByTestId("refresh-now").click();
    await expect(details.getByTestId("details-message")).toHaveText("2 features", { timeout: 3_000 });
  }).toPass({ timeout: 60_000, intervals: [5_000] });
  expect(await revision()).toBeGreaterThan(r0);
  await expect(details.getByTestId("refresh-state")).toContainText("REST · last updated");
});

test("EDIT-01..05: working copy of a public layer — table edit, calculator, filter, draw, validate, undo/redo, export, reload; the pinned source is unchanged", async ({ page }) => {
  await signInAndOpen(page);
  // Public source facts before editing.
  await inspectLayer(page, "Water bodies");
  const pub = page.getByLabel("Source");
  const pinned = await pub.locator("dt", { hasText: "Revision" }).locator("xpath=following-sibling::dd").textContent();
  const pubCount = await page.evaluate(async () => {
    const r = await fetch("/api/v1/query", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Solvor-Request": "1" },
      body: JSON.stringify({ datasetLogicalId: "osm.water", predicate: "intersects", geometry: { type: "Polygon", coordinates: [[[4.3, 51.97], [4.42, 51.97], [4.42, 52.06], [4.3, 52.06], [4.3, 51.97]]] } }),
    });
    return ((await r.json()) as { ids: number[] }).ids.length;
  });

  await page.getByTestId("working-copy").click();
  await expect(page.getByText(/Working copy “.*” added\./)).toBeVisible({ timeout: 60_000 });
  const copyName = ((await page.getByText(/Working copy “.*” added\./).textContent()) ?? "").match(/“(.*)”/)?.[1] ?? "";
  expect(copyName).not.toBe("");
  await inspectLayer(page, copyName);
  await layerItem(page, copyName).getByTestId("open-table").click();
  const table = page.getByTestId("attribute-table");
  await expect(table).toContainText("revision 1");

  // Inline edit of the first row's "name" (EDIT-01), then undo / redo (EDIT-05).
  const firstRow = table.locator("tbody tr").first();
  const fid = Number(await firstRow.locator("td").nth(1).textContent());
  await firstRow.locator('td[data-field="name"]').dblclick();
  await table.getByLabel(`Edit name of ${fid}`).fill("Phase 2 edit");
  await table.getByLabel(`Edit name of ${fid}`).press("Enter");
  await expect(firstRow.locator('td[data-field="name"]')).toHaveText("Phase 2 edit");
  await expect(table).toContainText("revision 2");
  await table.getByTestId("table-undo").click();
  await expect(table).toContainText("revision 3");
  await expect(firstRow.locator('td[data-field="name"]')).not.toHaveText("Phase 2 edit");
  await table.getByTestId("table-redo").click();
  await expect(table).toContainText("revision 4");
  await expect(firstRow.locator('td[data-field="name"]')).toHaveText("Phase 2 edit");

  // Field calculator (EDIT-02): a new real field from an expression over geometry.
  await table.getByTestId("calc-open").click();
  const calc = page.getByTestId("calc");
  await calc.getByLabel("Target field").selectOption("__new__");
  await calc.getByLabel("New field name").fill("area_ha");
  await calc.getByLabel("New field type").selectOption("real");
  await calc.getByLabel("Calculator expression").fill("round($area / 10000, 3)");
  await calc.getByTestId("calc-run").click();
  await expect(table.locator("th", { hasText: "area_ha" })).toBeVisible();
  await expect(table).toContainText("revision 5");

  // Attribute filter (EDIT-03): the expression language, same rows as the API query.
  const rowsOf = async () => Number(((await table.locator("h2").textContent()) ?? "").match(/· ([\d,]+) rows/)?.[1]?.replace(/,/g, ""));
  const allRows = await rowsOf();
  await table.getByTestId("table-filter").fill('"area_ha" > 1');
  await table.getByTestId("table-filter").press("Enter");
  // Wait for the filtered count (the heading updates when the query returns).
  await expect.poll(rowsOf, { timeout: 20_000 }).not.toBe(allRows);
  const filtered = await rowsOf();
  expect(filtered).toBeGreaterThan(0);
  expect(filtered).toBeLessThan(allRows);
  await table.getByRole("button", { name: "Clear filter" }).click();

  // Visual query builder (EDIT-04): the same condition built from controls gives the same rows,
  // and shows the expression it runs.
  await table.getByRole("button", { name: "Query builder" }).click();
  const qb = table.getByTestId("query-builder");
  await qb.getByLabel("Condition 1 field").selectOption("area_ha");
  await qb.getByLabel("Condition 1 operator").selectOption(">");
  await qb.getByLabel("Condition 1 value").fill("1");
  await expect(qb.getByTestId("qb-expression")).toHaveText('"area_ha" > 1');
  await qb.getByTestId("qb-run").click();
  await expect(table.locator("h2")).toContainText(`· ${filtered.toLocaleString("en-US")} rows`);
  await table.getByRole("button", { name: "Clear filter" }).click();
  await table.getByRole("button", { name: "Query builder" }).click();

  // Draw a polygon (EDIT-04), then validate the layer.
  await layerItem(page, copyName).getByTestId("start-editing").click();
  const toolbar = page.getByTestId("edit-toolbar");
  await expect(toolbar).toBeVisible();
  await jumpTo(page, [4.3575, 52.0105], 17);
  await toolbar.getByTestId("tool-edit-polygon").click();
  const box = (await page.locator('[data-testid="map"]').boundingBox()) ?? { x: 0, y: 0, width: 800, height: 600 };
  const pts = [[0.45, 0.45], [0.55, 0.45], [0.55, 0.55], [0.45, 0.55]];
  for (const [fx, fy] of pts) await page.mouse.click(box.x + box.width * (fx ?? 0), box.y + box.height * (fy ?? 0));
  await page.keyboard.press("Enter");
  await expect(table).toContainText("revision 6");
  await toolbar.getByTestId("edit-validate").click();
  await expect(toolbar.getByTestId("edit-message")).toContainText(/valid|problem/i);
  await toolbar.getByTestId("edit-stop").click();

  // Export (OUT): a GeoPackage download carrying the edit.
  await layerItem(page, copyName).getByTestId("open-details").click();
  const details = page.getByTestId("details-panel");
  await details.getByLabel("Export format").selectOption("gpkg");
  const [dl] = await Promise.all([page.waitForEvent("download"), details.getByTestId("export").click()]);
  expect(dl.suggestedFilename()).toMatch(/\.gpkg$/);
  const exported = path.join(SAMPLES, "..", `web-export-${dl.suggestedFilename()}`);
  await dl.saveAs(exported);
  await expect(details.getByTestId("lineage").locator('li[data-op="export"]')).toHaveCount(1);
  await expect(details.getByTestId("lineage").locator("li").first()).toHaveAttribute("data-op", /copy|import/);

  // Reload: the working copy keeps its edits and revision; the public source is still pinned.
  await page.reload();
  await waitMapIdle(page);
  await inspectLayer(page, copyName);
  await layerItem(page, copyName).getByTestId("open-table").click();
  await expect(page.getByTestId("attribute-table")).toContainText("revision 6");
  await expect(page.getByTestId("attribute-table").locator('td[data-field="name"]').first()).toHaveText("Phase 2 edit");
  await inspectLayer(page, "Water bodies");
  await expect(page.getByLabel("Source").locator("dt", { hasText: "Revision" }).locator("xpath=following-sibling::dd")).toHaveText(pinned ?? "");
  const pubAfter = await page.evaluate(async () => {
    const r = await fetch("/api/v1/query", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Solvor-Request": "1" },
      body: JSON.stringify({ datasetLogicalId: "osm.water", predicate: "intersects", geometry: { type: "Polygon", coordinates: [[[4.3, 51.97], [4.42, 51.97], [4.42, 52.06], [4.3, 52.06], [4.3, 51.97]]] } }),
    });
    return ((await r.json()) as { ids: number[] }).ids.length;
  });
  expect(pubAfter).toBe(pubCount);
  Object.assign(out, { workingCopy: copyName, editedFid: fid, editedName: "Phase 2 edit", pinnedRevision: pinned, webExport: exported });
});

test("OUT-05: offline package — estimate, build, link serves a manifest and byte ranges", async ({ page }) => {
  await signInAndOpen(page);
  await jumpTo(page, [4.3575, 52.0115], 14);
  await waitMapIdle(page);
  await page.getByRole("button", { name: "Offline", exact: true }).click();
  await page.getByLabel("Minimum zoom").fill("12");
  await page.getByLabel("Maximum zoom").fill("15");
  await page.getByLabel("Package name").fill("Phase 2 field kit");
  await page.getByTestId("pkg-estimate").click();
  await expect(page.getByTestId("estimate")).toContainText(/MB/);
  await page.getByTestId("pkg-build").click();
  await expect(page.getByTestId("pkg-built")).toContainText("Package ready", { timeout: 120_000 });
  const link = await page.getByTestId("pkg-link").inputValue();
  expect(link).toMatch(/\/api\/v1\/packages\/[A-Za-z0-9]+$/);

  // The link works without the owner's session (it is the capability), and files resume by range.
  const anon = await page.context().browser()?.newContext();
  const res = await anon?.request.get(link);
  expect(res?.status()).toBe(200);
  const body = (await res?.json()) as { manifest: { entries: Array<{ sha256: string; bytes: number; role: string; path: string }>; totalBytes: number; project: { name: string } }; filesBase: string };
  expect(body.manifest.project.name).toBeTruthy();
  expect(body.manifest.entries.some((e) => e.role === "catalog")).toBe(true);
  expect(body.manifest.entries.filter((e) => e.role === "user-layer").length).toBeGreaterThanOrEqual(3);
  const big = [...body.manifest.entries].sort((a, b) => b.bytes - a.bytes)[0];
  const base = new URL(body.filesBase, link).toString();
  const part = await anon?.request.get(`${base}/${big?.sha256}`, { headers: { Range: "bytes=100-199" } });
  expect(part?.status()).toBe(206);
  expect((await part?.body())?.length).toBe(100);
  await anon?.close();
  Object.assign(out, { packageLink: link, packageBytes: body.manifest.totalBytes, packageEntries: body.manifest.entries.length });
  if (process.env.SOLVOR_P2_OUT) {
    let prev: Record<string, unknown>;
    try {
      prev = JSON.parse(readFileSync(process.env.SOLVOR_P2_OUT, "utf8")) as Record<string, unknown>;
    } catch {
      prev = {};
    }
    writeFileSync(process.env.SOLVOR_P2_OUT, JSON.stringify({ ...prev, ...out }, null, 1));
  }
});
