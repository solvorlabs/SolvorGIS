/**
 * Hosted web, location gate (search, routing and demographics). Started by tests/gates/location/gate.py
 * with SOLVOR_LOCATION_OUT (facts), SOLVOR_LOCATION_DIR (exports), SOLVOR_LOCATION_CASES (oracle cases) and the
 * origin/destination point files SOLVOR_LOCATION_ORIGINS / SOLVOR_LOCATION_DESTS.
 */
import { writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { type Page, expect, test } from "@playwright/test";
import { randomCredentials, waitMapIdle } from "./helpers";
import { type Adapter, type Job, jobChecks, routeChecks, searchChecks, uiFlow } from "./location-shared";

test.describe.configure({ mode: "serial" });

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const OUT_DIR = process.env.SOLVOR_LOCATION_DIR ?? path.join(ROOT, "tests", "proof-output", "location");
const owner = randomCredentials();
let projectUrl = "";
let projectId = "";

async function call<T>(page: Page, method: string, url: string, data?: unknown): Promise<T> {
  const r = await page.request.fetch(url, { method, data, headers: { "X-Solvor-Request": "1" } });
  expect(r.ok(), `${method} ${url}: ${r.status()} ${await r.text()}`).toBe(true);
  return (await r.json()) as T;
}

function adapter(page: Page): Adapter {
  const P = `/api/v1/projects/${projectId}`;
  const qs = (o: Record<string, unknown>) =>
    new URLSearchParams(Object.entries(o).filter(([, v]) => v !== undefined && v !== null).map(([k, v]) => [k, Array.isArray(v) ? v.join(",") : String(v)])).toString();
  return {
    info: () => call(page, "GET", `${P}/location/info`),
    search: (q, near, radiusM) => call(page, "GET", `${P}/location/search?${qs({ q, near: near?.join(","), radiusM, limit: 10 })}`),
    reverse: (q) => call(page, "GET", `${P}/location/reverse?${qs(q)}`),
    coords: (text, datum) => call(page, "POST", "/api/v1/location/coordinates", { text, datum: datum ?? "wgs84" }),
    async route(req) {
      const r = await page.request.post(`${P}/routing/route`, { data: req, headers: { "X-Solvor-Request": "1" } });
      const body = await r.json();
      return r.ok() ? body : { error: body };
    },
    optimize: (req) => call(page, "POST", `${P}/routing/optimize`, req),
    datasets: () => call(page, "GET", `${P}/datasets`),
    submit: async (name, steps) => (await call<{ jobs: Job[] }>(page, "POST", `${P}/jobs`, { name, steps })).jobs,
    get: (id) => call(page, "GET", `/api/v1/jobs/${id}`),
    async exportFile(id, format, name) {
      const r = await page.request.post(`${P}/datasets/${id}/export`, { data: { format }, headers: { "X-Solvor-Request": "1" } });
      expect(r.ok(), await r.text()).toBe(true);
      const f = path.join(OUT_DIR, name);
      writeFileSync(f, await r.body());
      return f;
    },
    terrainSources: async () => (await call<{ sources: Array<{ id: string }> }>(page, "GET", `${P}/elevation/sources`)).sources,
    profile: (req) => call(page, "POST", `${P}/elevation/profile`, req),
    estimate: (req) => call(page, "POST", `${P}/packages/estimate`, req),
  };
}

const nav = (page: Page) => (name: string) => page.getByRole("navigation", { name: "Workspace" }).getByRole("button", { name, exact: true }).click();

async function open(page: Page, first = false) {
  await page.goto("/");
  if (first) {
    await page.getByRole("button", { name: /Create an account/ }).click();
    await page.getByLabel("Email").fill(owner.email);
    await page.getByLabel(/^Password/).fill(owner.password);
    await page.getByRole("button", { name: "Create account" }).click();
    await page.getByRole("button", { name: /Open the example project/ }).click();
    await expect(page).toHaveURL(/\/p\/project_/);
    projectUrl = page.url();
    projectId = projectUrl.split("/p/")[1] ?? "";
  } else {
    await page.getByLabel("Email").fill(owner.email);
    await page.getByLabel(/^Password/).fill(owner.password);
    await page.getByRole("button", { name: "Sign in" }).click();
    await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible();
    await page.goto(projectUrl);
  }
  await waitMapIdle(page);
}

test("LOCATION-01/02: offline-capable place search linked to a constrained route, catchment and population in the UI", async ({ page }) => {
  test.setTimeout(600_000);
  await open(page, true);
  await uiFlow("web", adapter(page), page);
});

test("LOCATION-01: search, reverse lookup, administrative areas, coordinates and coverage", async ({ page }) => {
  test.setTimeout(300_000);
  await open(page);
  await searchChecks("web", adapter(page));
});

test("LOCATION-01: changing the search cancels the previous hosted request", async ({ page }) => {
  await open(page);
  const oldSearch = (url: URL) =>
    url.pathname.endsWith("/location/search") && url.searchParams.get("q") === "Stadhuis Delft";
  const intercepted = Promise.withResolvers<undefined>();
  const release = Promise.withResolvers<undefined>();
  await page.route(oldSearch, async (route) => {
    intercepted.resolve(undefined);
    await release.promise;
    await route.continue().catch(() => undefined);
  });
  try {
    const box = page.getByRole("combobox").getByRole("searchbox");
    await box.fill("Stadhuis Delft");
    await intercepted.promise;
    const cancelled = page.waitForEvent("requestfailed", (request) => oldSearch(new URL(request.url())));
    await box.fill("Markt");
    const request = await cancelled;
    expect(request.failure()?.errorText).toBe("net::ERR_ABORTED");
    const places = page.getByRole("group", { name: "Places", exact: true });
    await expect(places.getByRole("option", { name: /Markt/i }).first()).toBeVisible();
  } finally {
    release.resolve(undefined);
  }
});

test("LOCATION-02/03: directed graph, time vs distance, multi-stop, modes, coverage, optimization, route profile", async ({ page }) => {
  test.setTimeout(300_000);
  await open(page);
  await routeChecks("web", adapter(page));
});

test("LOCATION-03/04: matrix, reproducible catchment population, isochrones, population maps and fields, package products", async ({ page }) => {
  test.setTimeout(900_000);
  await open(page);
  await nav(page)("Add Data");
  await page.getByTestId("file-input").setInputFiles([process.env.SOLVOR_LOCATION_ORIGINS ?? "", process.env.SOLVOR_LOCATION_DESTS ?? ""]);
  await page.getByTestId("import-run").click();
  await expect(page.getByTestId("import-item").getByTestId("import-result")).toHaveCount(2, { timeout: 120_000 });
  await jobChecks("web", adapter(page), page);
});
