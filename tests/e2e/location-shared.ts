/**
 * Location checks shared by the web and desktop specs (search, coordinates, routing, matrix,
 * catchment with WorldPop, population maps). Each target supplies an adapter for its transport;
 * the facts written for the gate are identical, so the gate compares both with the oracles and
 * with each other.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { type Page, expect } from "@playwright/test";

export type Job = { id: string; state: string; result: { outputs: string[]; digest: string; stats: Record<string, unknown>; warnings: string[] } | null; error: { message: string; code: string } | null };
export type Dataset = { id: string; name: string; kind: string };
type Any = Record<string, unknown> & { [k: string]: any }; // eslint-disable-line @typescript-eslint/no-explicit-any

export interface Adapter {
  info(): Promise<Any>;
  search(q: string, near?: [number, number], radiusM?: number): Promise<Any>;
  reverse(q: Record<string, unknown>): Promise<Any>;
  coords(text: string, datum?: string): Promise<Any>;
  /** Resolves with the route, or `{ error: { code, message } }`. */
  route(req: Record<string, unknown>): Promise<Any>;
  optimize(req: Record<string, unknown>): Promise<Any>;
  datasets(): Promise<Dataset[]>;
  submit(name: string, steps: Array<{ spec: Record<string, unknown>; dependsOn?: number[] }>): Promise<Job[]>;
  get(id: string): Promise<Job>;
  /** Export a dataset; returns a local file path. */
  exportFile(id: string, format: "gpkg" | "geotiff", name: string): Promise<string>;
  terrainSources(): Promise<Array<{ id: string }>>;
  profile(req: Record<string, unknown>): Promise<Any>;
  estimate(req: Record<string, unknown>): Promise<Any>;
}

export const cases = JSON.parse(process.env.SOLVOR_LOCATION_CASES ?? "{}") as Any;

export function record(target: string, v: Record<string, unknown>) {
  const f = process.env.SOLVOR_LOCATION_OUT;
  if (!f) return;
  let all: Record<string, Record<string, unknown>>;
  try {
    all = JSON.parse(readFileSync(f, "utf8"));
  } catch {
    all = {};
  }
  all[target] = { ...(all[target] ?? {}), ...v };
  writeFileSync(f, JSON.stringify(all, null, 1));
}

export async function wait(a: Adapter, page: Page, j0: Job): Promise<Job> {
  for (let i = 0; i < 600; i++) {
    const j = await a.get(j0.id);
    if (j.state === "succeeded" || j.state === "failed" || j.state === "cancelled") return j;
    await page.waitForTimeout(400);
  }
  throw new Error(`job ${j0.id} did not finish`);
}

async function chain(a: Adapter, page: Page, name: string, steps: Array<{ spec: Record<string, unknown>; dependsOn?: number[] }>): Promise<Job[]> {
  const jobs = await a.submit(name, steps);
  const out: Job[] = [];
  for (const j of jobs) out.push(await wait(a, page, j));
  return out;
}

const pt = (p: number[]) => ({ lon: p[0], lat: p[1] });
const brief = (h: Any) => ({ name: h.name, kind: h.kind, class: h.class, label: h.label, matched: h.matched, matchQuality: h.matchQuality, partial: h.partial ?? null, housenumber: h.housenumber ?? null, point: [h.lon, h.lat], feature: h.feature ?? null, revision: h.provenance?.revision });

/** Search, reverse lookup and coordinates (LOCATION-01). */
export async function searchChecks(target: string, a: Adapter) {
  const search: Record<string, unknown> = {};
  for (const q of ["Stadhuis Delft", cases.address as string, "Oude Delft 9999", "societeit confide", "Amsterdam Centraal"]) {
    const r = await a.search(q);
    search[q] = { parsed: r.parsed, message: r.message ?? null, hits: (r.hits as Any[]).slice(0, 5).map(brief) };
  }
  const ap = await a.search("apotheek", cases.station, 3000);
  search.apotheek = { parsed: ap.parsed, hits: (ap.hits as Any[]).slice(0, 5).map(brief) };
  const rev = (r: Any) => ({ rankedBy: r.rankedBy, coverage: r.coverage, message: r.message ?? null, admin: r.admin, nearest: (r.nearest as Any[]).map((n) => ({ ...brief(n), distance: n.distance, units: n.units })) });
  const reverse = {
    address: rev(await a.reverse({ lon: cases.addressPoint[0], lat: cases.addressPoint[1], kinds: ["address"] })),
    pharmacy: rev(await a.reverse({ lon: cases.station[0], lat: cases.station[1], category: "pharmacy", units: "km", limit: 3 })),
    pharmacyByRoute: rev(await a.reverse({ lon: cases.station[0], lat: cases.station[1], category: "pharmacy", by: "route", mode: "walk", limit: 3 })),
    outside: rev(await a.reverse({ lon: cases.far[0], lat: cases.far[1] })),
  };
  const coords = {
    dms: await a.coords("52.0116N 4.3571E"),
    utm: await a.coords("52.0116, 4.3571"),
    utmInput: null as Any | null,
    ambiguous: await a.coords("52.0116, 4.3571"),
    ed50: await a.coords("52.0116N 4.3571E", "ed50"),
  };
  coords.utmInput = await a.coords(String((coords.utm?.candidates as Any[])?.[0]?.display?.utm ?? ""));
  expect((search["Stadhuis Delft"] as Any).hits[0].name).toBe("Stadhuis Delft");
  record(target, { search, reverse, coords });
}

/** Routes: directed graph, time vs distance, multi-stop, modes, coverage, optimization, profile (LOCATION-02/03). */
export async function routeChecks(target: string, a: Adapter) {
  const r = async (stops: number[][], mode = "car", objective = "fastest") => a.route({ stops: stops.map(pt), mode, objective });
  const d = (x: Any) => (x.error ? null : (x.distanceM as number));
  const oneway = [];
  for (const c of cases.oneway as Any[]) {
    const ab = await r([c.a, c.b]);
    const ba = await r([c.b, c.a]);
    const wba = await r([c.b, c.a], "walk", "shortest");
    oneway.push({ fid: c.fid, name: c.name, abM: c.abM, carAB: d(ab), carBA: d(ba), walkBA: d(wba) });
  }
  const timeVsDistance = [];
  for (const [p, q] of cases.timeVsDistance as number[][][]) {
    const f = await r([p as number[], q as number[]], "car", "fastest");
    const s = await r([p as number[], q as number[]], "car", "shortest");
    if (f.error || s.error) continue;
    timeVsDistance.push({ from: p, to: q, fastest: { d: f.distanceM, t: f.timeS }, shortest: { d: s.distanceM, t: s.timeS } });
  }
  const ms = cases.multistop as number[][];
  const multi = await r(ms);
  const single = [d(await r([ms[0] as number[], ms[1] as number[]])), d(await r([ms[1] as number[], ms[2] as number[]]))];
  const modes: Record<string, unknown> = {};
  for (const m of ["car", "walk", "bike"]) {
    const x = await r([ms[0] as number[], ms[2] as number[]], m);
    modes[m] = { reachable: x.reachable === true, distanceM: x.distanceM, minutes: x.minutes, costing: x.costing };
  }
  const oc = await r([ms[0] as number[], cases.far]);
  const opt = await a.optimize({ stops: (cases.optimize as number[][]).map(pt), mode: "car", objective: "fastest", keepFirst: true, keepLast: true });
  const src = (await a.terrainSources()).find((s) => s.id.startsWith("public:"));
  const line = (multi.legs as Any[]).flatMap((l) => l.shape);
  const profile = src ? await a.profile({ line, intervalM: 30, interpolation: "bilinear", source: src.id }) : null;
  record(target, {
    routes: {
      oneway,
      timeVsDistance,
      multistop: { total: multi.distanceM, legs: (multi.legs as Any[]).map((l) => l.distanceM), single, data: multi.data, timeModel: multi.timeModel },
      modes,
      outOfCoverage: oc.error ?? null,
      optimize: { order: opt.order, method: opt.method, costBefore: opt.costBefore, costAfter: opt.costAfter, note: opt.methodNote },
      profile: profile ? { samples: profile.samples, gaps: profile.gaps, intervalM: profile.intervalM } : null,
    },
  });
  expect(multi.reachable).toBe(true);
}

/** Matrix, catchment population (twice), isochrones, population maps and fields (LOCATION-03/04). */
export async function jobChecks(target: string, a: Adapter, page: Page) {
  const ds = await a.datasets();
  const origins = ds.find((x) => x.name.startsWith("od-origins")) as Dataset;
  const dests = ds.find((x) => x.name.startsWith("od-destinations")) as Dataset;
  expect(origins && dests, ds.map((x) => x.name).join(", ")).toBeTruthy();
  const [mx] = await chain(a, page, "OD matrix", [{ spec: { tool: "odMatrix", origins: { kind: "dataset", id: origins.id }, destinations: { kind: "dataset", id: dests.id }, mode: "car", objective: "fastest", labelField: "name", options: { outputName: "OD matrix" } } }]);
  expect(mx?.state, mx?.error?.message).toBe("succeeded");
  const mxFile = await a.exportFile(mx?.result?.outputs[0] ?? "", "gpkg", `${target}-matrix.gpkg`);
  // Individual routes for every reachable pair (matrix cells must agree).
  const opts = [cases.station, cases.stadhuis, cases.far];
  const dsts = [[4.37, 52.005], [4.361, 52.017]];
  const single: Record<string, number> = {};
  for (let i = 0; i < 2; i++) for (let j = 0; j < 2; j++) {
    const x = await a.route({ stops: [pt(opts[i]), pt(dsts[j] as number[])], mode: "car", objective: "fastest" });
    if (!x.error) single[`${i},${j}`] = x.distanceM as number;
  }
  // Catchment: exact reachable roads within 5 and 10 min by car as a 50 m footprint, then WorldPop.
  const steps = [
    { spec: { tool: "serviceArea", origin: cases.stadhuis, mode: "car", contours: [5, 10], footprintM: 50, options: { outputName: "Catchment" } } },
    { spec: { tool: "population", zones: { kind: "step", step: 0 }, fields: ["total"], options: { outputName: "Catchment population" } }, dependsOn: [0] },
  ];
  const run1 = await chain(a, page, "Catchment run 1", steps);
  const run2 = await chain(a, page, "Catchment run 2", steps);
  for (const j of [...run1, ...run2]) expect(j.state, j.error?.message).toBe("succeeded");
  const popJob = run1[1] as Job;
  const catchFile = await a.exportFile(popJob.result?.outputs[0] ?? "", "gpkg", `${target}-catchment.gpkg`);
  const [iso] = await chain(a, page, "Isochrones", [{ spec: { tool: "isochrone", origin: cases.stadhuis, mode: "car", contours: [5, 10], options: { outputName: "Isochrones" } } }]);
  expect(iso?.state, iso?.error?.message).toBe("succeeded");
  const isoFile = await a.exportFile(iso?.result?.outputs[0] ?? "", "gpkg", `${target}-isochrones.gpkg`);
  const [cnt] = await chain(a, page, "Population count", [{ spec: { tool: "populationMap", year: 2025, field: "total", style: "count", options: { outputName: "Population count" } } }]);
  const [den] = await chain(a, page, "Population density", [{ spec: { tool: "populationMap", year: 2025, field: "total", style: "density", options: { outputName: "Population density" } } }]);
  const [badField] = await chain(a, page, "Population 2020 female", [{ spec: { tool: "population", zones: { kind: "dataset", id: popJob.result?.outputs[0] }, year: 2020, fields: ["female"] } }]);
  const [fields] = await chain(a, page, "Population age and sex", [{ spec: { tool: "populationMap", year: 2025, field: "female", style: "count" } }]);
  const [male] = await chain(a, page, "Population male", [{ spec: { tool: "populationMap", year: 2025, field: "male", style: "count" } }]);
  const [kids] = await chain(a, page, "Population 0-14", [{ spec: { tool: "populationMap", year: 2025, field: "age_0_14", style: "count" } }]);
  const band = (j: Job | undefined) => ((j?.result?.stats.bands as Any[]) ?? [])[0] ?? {};
  const lat = (cases.popGrid.latTop as number) - 0.07;
  const res = Math.abs(cases.popGrid.res[0] as number);
  const cellKm2 = ((111_320 * Math.cos((lat * Math.PI) / 180) * res) * (110_574 * res)) / 1e6;
  const est = await a.estimate({ name: "p6", bbox: [4.34, 52.0, 4.37, 52.02], minZoom: 12, maxZoom: 13, project: {}, userLayers: [], includeImagery: false, includeSearch: true, includeRouting: true, includePopulation: true });
  record(target, {
    matrix: { file: mxFile, cells: await readMatrix(page, mxFile), single, expectedCells: 6, stats: mx?.result?.stats },
    catchment: { file: catchFile, digests: [run1[1]?.result?.digest, run2[1]?.result?.digest], footprintDigests: [run1[0]?.result?.digest, run2[0]?.result?.digest], stats: popJob.result?.stats, warnings: popJob.result?.warnings },
    isochrone: { file: isoFile, ...(await isoFacts(page, isoFile, cases.stadhuis)), method: String(iso?.result?.stats.method ?? ""), warnings: iso?.result?.warnings },
    populationMap: { countTotal: cnt?.result?.stats.totalPeople, densityRatio: (band(den).max as number) / (band(cnt).max as number), expectedRatio: 1 / cellKm2, units: [cnt?.result?.stats.units, den?.result?.stats.units] },
    populationFieldError: badField?.error?.message ?? null,
    fieldTotals: { female: fields?.result?.stats.totalPeople, male: male?.result?.stats.totalPeople, age_0_14: kids?.result?.stats.totalPeople },
    packageRoles: (est.entries as Any[]).map((e) => e.role),
  });
}

/** Rows of an exported matrix GeoPackage (read with the gate's Python, in file order). */
async function readMatrix(_page: Page, file: string): Promise<Any[]> {
  const { execFileSync } = await import("node:child_process");
  const py = process.env.SOLVOR_PYTHON ?? "python";
  const out = execFileSync(py, ["-c", `import json,sqlite3,sys;c=sqlite3.connect(sys.argv[1]);t=c.execute("select table_name from gpkg_contents").fetchone()[0];rows=c.execute(f'select origin_index,destination_index,status,distance_m,time_s from "{t}" order by fid').fetchall();print(json.dumps([dict(zip(["origin_index","destination_index","status","distance_m","time_s"],r)) for r in rows]))`, file], { encoding: "utf8" });
  return JSON.parse(out);
}

async function isoFacts(_page: Page, file: string, origin: number[]): Promise<Any> {
  const { execFileSync } = await import("node:child_process");
  const py = process.env.SOLVOR_PYTHON ?? "python";
  const code = `import json,sys
from osgeo import ogr
ds=ogr.Open(sys.argv[1]);l=ds.GetLayer(0);p=ogr.CreateGeometryFromWkt(f"POINT({sys.argv[2]} {sys.argv[3]})")
rows=sorted(((f.GetField("contour"),f.GetGeometryRef().GetArea(),f.GetGeometryRef().Contains(p)) for f in l))
print(json.dumps({"contours":[r[0] for r in rows],"containsOrigin":all(r[2] for r in rows),"growing":all(rows[i][1]<rows[i+1][1] for i in range(len(rows)-1)) and len(rows)>1}))`;
  return JSON.parse(execFileSync(py, ["-c", code, file, String(origin[0]), String(origin[1])], { encoding: "utf8" }));
}

/** UI: offline place search linked to a constrained route, then a catchment with population. */
export async function uiFlow(target: string, a: Adapter, page: Page) {
  const box = page.getByRole("combobox").getByRole("searchbox");
  await box.click();
  await box.fill("Stadhuis Delft");
  const place = page.getByRole("option", { name: /Stadhuis Delft/ }).first();
  await expect(place).toBeVisible({ timeout: 15_000 });
  await box.fill("Stadhuis Delft");
  const dirTo = page.getByRole("option", { name: "Directions to Stadhuis Delft" });
  await expect(dirTo).toBeVisible({ timeout: 15_000 });
  await dirTo.dispatchEvent("mousedown");
  const panel = page.getByTestId("directions-panel");
  await expect(panel).toBeVisible();
  await expect(panel.getByTestId("route-data-age")).toContainText("OpenStreetMap");
  // From: typed coordinates (parsed by the host), chosen from the suggestions.
  const from = panel.getByTestId("stop-0").getByRole("textbox");
  await from.fill(`${cases.station[1]}, ${cases.station[0]}`);
  const sug = panel.getByTestId("stop-0").getByRole("option").first();
  await expect(sug).toBeVisible({ timeout: 15_000 });
  await sug.dispatchEvent("mousedown");
  await expect(panel.getByTestId("stop-1").getByRole("textbox")).toHaveValue("Stadhuis Delft");
  await panel.getByRole("button", { name: "Route", exact: true }).click();
  const result = panel.getByTestId("route-result");
  await expect(result).toBeVisible({ timeout: 30_000 });
  const uiDistance = Number(await result.getAttribute("data-distance"));
  const reachable = (await result.getAttribute("data-reachable")) === "true";
  const api = await a.route({ stops: [pt(cases.station), pt(cases.stadhuis)], mode: "car", objective: "fastest" });
  // The route is drawn: legs and numbered stops in the overlay source.
  await expect(page.getByTestId("route-leg")).toHaveCount(1);
  // Reachable area with population.
  await panel.getByLabel("Minutes").fill("5, 10");
  await panel.getByRole("button", { name: "Find reachable area" }).click();
  await expect(panel.getByTestId("reach-population-row")).toHaveCount(2, { timeout: 180_000 });
  const rows = await panel.getByTestId("reach-population-row").evaluateAll((els) => els.map((e) => ({ contour: e.getAttribute("data-contour"), people: Number(e.getAttribute("data-people")) })));
  // Population panel: field and style selectors, a density map.
  await page.getByRole("combobox").getByRole("searchbox").fill("Open Population");
  await page.getByRole("option", { name: "Open Population" }).dispatchEvent("mousedown");
  const pp = page.getByTestId("population-panel");
  await expect(pp.getByTestId("population-source")).toContainText("WorldPop");
  await pp.getByLabel("Year").selectOption("2020");
  await expect(pp.getByLabel("Field").locator("option", { hasText: "Female" })).toBeDisabled();
  await pp.getByLabel("Year").selectOption("2025");
  await pp.getByLabel("Field").selectOption("female");
  await pp.getByLabel("People per km²").check();
  await pp.getByRole("button", { name: "Add population map" }).click();
  await expect(pp.getByTestId("population-job").first()).toHaveAttribute("data-state", "succeeded", { timeout: 120_000 });
  record(target, { ui: { routeDistance: uiDistance, routeReachable: reachable, apiDistance: api.distanceM, catchmentRows: rows } });
}
