/** Population, elevation, travel tools and packages outside the installed region. */
import { describe, expect, it } from "vitest";
import type { ProjectDocument } from "@solvor/contracts";
import { packageBasemap } from "../src/basemaps";
import { metresBetween, nearbyQuery, photonNearby } from "../src/online";
import { chainMessage, needsOnline, onlineDescription, placeOf } from "../src/onlineAnalysis";
import { boxPolygon, defaultPopulationYear, gridCells, worldpopMessage } from "../src/onlinePopulation";
import { elevationTooBig } from "../src/components/OsmData";
import type { Workspace } from "../src/store";

describe("population (WorldPop)", () => {
  it("uses the current year within 2015-2030", () => {
    expect(defaultPopulationYear(new Date("2026-11-27"))).toBe(2026);
    expect(defaultPopulationYear(new Date("2040-01-01"))).toBe(2030);
    expect(defaultPopulationYear(new Date("2010-01-01"))).toBe(2015);
  });
  it("sizes grids and explains refusals", () => {
    expect(gridCells(10, "100m")).toBe(1000);
    expect(gridCells(10, "1km")).toBe(10);
    expect(worldpopMessage(413, { error: "area_limit_exceeded" })).toMatch(/up to [0-9,. ]+ km²/);
    expect(worldpopMessage(429, { error: "rate_limit_exceeded" })).toMatch(/daily limit/);
    expect(worldpopMessage(429, { error: "minute_limit_exceeded" })).toMatch(/busy/);
    expect(boxPolygon([0, 0, 1, 2]).coordinates[0]).toHaveLength(5);
  });
});

describe("elevation for the view", () => {
  it("allows up to one degree on each side", () => {
    expect(elevationTooBig([75.7, 26.8, 75.9, 27.0])).toBe(false);
    expect(elevationTooBig([75, 26, 76.5, 27])).toBe(true);
    expect(elevationTooBig(null)).toBe(true);
  });
});

describe("nearby places", () => {
  it("measures distances and asks for named places around the point", () => {
    expect(metresBetween([0, 0], [0, 1])).toBeCloseTo(111195, -2);
    const q = nearbyQuery([75.8267, 26.9239], 500);
    expect(q).toContain("(around:500,26.923900,75.826700)");
    expect(q).toContain('nwr["name"]["amenity"]');
  });
  it("keeps named shops, amenities and stops from Photon, nearest first", () => {
    const f = (key: string, value: string, name: string | undefined, lon: number) => ({ properties: { osm_key: key, osm_value: value, name }, geometry: { coordinates: [lon, 0] as [number, number] } });
    const out = photonNearby([f("highway", "primary", "Main Road", 0.001), f("amenity", "cafe", "Chai", 0.002), f("shop", "art", "Gallery", 0.001), f("amenity", "bench", undefined, 0), f("highway", "bus_stop", "Gate", 0.003)], [0, 0]);
    expect(out.map((n) => n.name)).toEqual(["Gallery", "Chai", "Gate"]);
    expect(out[2]?.kind).toBe("Bus stop");
  });
});

describe("Analyze tools online", () => {
  const DELFT: [number, number, number, number] = [4.35, 52.0, 4.37, 52.02];
  const JAIPUR: [number, number, number, number] = [75.7, 26.8, 75.9, 27.0];
  const ws = (datasets: Record<string, unknown>, opts: { pop?: boolean; view?: [number, number, number, number] } = {}) =>
    ({
      getState: () => ({
        catalog: { region: { bbox: [4.3, 51.96, 4.42, 52.05] }, datasets: opts.pop === false ? [] : [{ kind: "population" }] },
        datasets,
        mapApi: { bounds: () => opts.view ?? DELFT },
      }),
    }) as unknown as Workspace;
  it("goes online only for travel and population tools outside the region", () => {
    expect(needsOnline(ws({}), { tool: "isochrone", origin: [75.8, 26.9] })).toBe(true);
    expect(needsOnline(ws({}), { tool: "isochrone", origin: [4.36, 52.01] })).toBe(false);
    expect(needsOnline(ws({}), { tool: "buffer", origin: [75.8, 26.9] })).toBe(false);
    const d = ws({ a: { bbox: [75.7, 26.8, 75.9, 27.0] }, b: { bbox: [4.35, 52.0, 4.37, 52.02] } });
    expect(needsOnline(d, { tool: "population", zones: { kind: "dataset", id: "a" } })).toBe(true);
    expect(needsOnline(d, { tool: "population", zones: { kind: "dataset", id: "b" } })).toBe(false);
    expect(needsOnline(d, { tool: "odMatrix", origins: { kind: "dataset", id: "a" }, destinations: { kind: "dataset", id: "a" } })).toBe(true);
  });
  it("takes a point for any geometry", () => {
    expect(placeOf({ type: "Point", coordinates: [1, 2] })).toEqual([1, 2]);
    expect(placeOf({ type: "Polygon", coordinates: [[[0, 0], [2, 0], [2, 4], [0, 0]]] })).toEqual([1, 2]);
    expect(placeOf(null)).toBeNull();
  });
  it("makes population maps online outside the region or without an installed product", () => {
    expect(needsOnline(ws({}), { tool: "populationMap" })).toBe(false);
    expect(needsOnline(ws({}, { view: JAIPUR }), { tool: "populationMap" })).toBe(true);
    expect(needsOnline(ws({}), { tool: "populationMap", options: { aoi: JAIPUR } })).toBe(true);
    expect(needsOnline(ws({}, { pop: false }), { tool: "populationMap" })).toBe(true);
    const d = ws({ b: { bbox: DELFT } }, { pop: false });
    expect(needsOnline(d, { tool: "population", zones: { kind: "dataset", id: "b" } })).toBe(true);
    expect(needsOnline(d, { tool: "population", zones: { kind: "public", logicalId: "x" } })).toBe(false);
  });
  it("describes the online tools and refuses them in chains", () => {
    expect(onlineDescription("isochrone", true)).toMatch(/^For this area: .*FOSSGIS/);
    expect(onlineDescription("populationMap", false)).toMatch(/^Without installed population data: .*WorldPop/);
    expect(onlineDescription("buffer", true)).toBeNull();
    expect(chainMessage("Service area")).toMatch(/Run it on its own/);
    expect(chainMessage("Service area")).not.toMatch(/Delft/);
  });
});

describe("offline packages elsewhere", () => {
  const doc = (basemap: string) => ({ basemap, basemaps: {} }) as unknown as ProjectDocument;
  it("downloads the on-screen street basemap within the provider's limits", () => {
    const r = packageBasemap(doc("street"), [75.78, 26.9, 75.84, 26.95], 15, "Jaipur");
    expect(r?.request.kind).toBe("street");
    expect(r?.request.styleUrl).toMatch(/^https:\/\//);
    expect(r?.request.maxzoom).toBeLessThanOrEqual(15);
    expect(r && r.estimate.tiles).toBeLessThanOrEqual(r?.request.limits.maxTiles ?? 0);
  });
  it("has nothing to download for no basemap or a custom one", () => {
    expect(packageBasemap(doc("none"), [0, 0, 0.1, 0.1], 14, "x")).toBeNull();
    expect(packageBasemap(doc("custom:abc"), [0, 0, 0.1, 0.1], 14, "x")).toBeNull();
  });
});
