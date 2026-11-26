/** Online routing outside the installed graph, and data set layers for any area. */
import { describe, expect, it } from "vitest";
import { OSM_CATEGORIES, keepGeometry, osmCategoryOf, overpassQuery } from "../src/online";
import { decodePolyline6, routingMessage, routingSlot } from "../src/onlineRouting";

describe("online routing", () => {
  it("decodes Valhalla's precision-6 polylines to lon/lat", () => {
    // Two points, (lat 38.5, lon -120.2) and (lat 40.7, lon -120.95), encoded at 1e6.
    const enc = "_izlhA~rlgdF_{geC~ywl@";
    const pts = decodePolyline6(enc);
    expect(pts).toHaveLength(2);
    expect(pts[0]?.[0]).toBeCloseTo(-120.2, 5);
    expect(pts[0]?.[1]).toBeCloseTo(38.5, 5);
    expect(pts[1]?.[0]).toBeCloseTo(-120.95, 5);
    expect(pts[1]?.[1]).toBeCloseTo(40.7, 5);
    expect(decodePolyline6("")).toEqual([]);
  });
  it("explains the service's errors and tells unreachable places apart", () => {
    expect(routingMessage(442, 400, "No path could be found").unreachable).toBe(true);
    expect(routingMessage(171, 400, "").text).toMatch(/no road/);
    expect(routingMessage(154, 400, "").text).toMatch(/1,500 km/);
    expect(routingMessage(null, 429, "").text).toMatch(/busy/);
    expect(routingMessage(null, 503, "").unreachable).toBe(false);
  });
  it("keeps at least one second between requests", async () => {
    let t = 1_000_000;
    const now = () => t;
    const a = await routingSlot(now);
    t += 10;
    const p = routingSlot(now);
    const b = await p;
    expect(b - a).toBeGreaterThanOrEqual(1000);
  });
});

describe("data set layers for any area", () => {
  it("has an online category for each OpenStreetMap layer of the data set", () => {
    for (const id of ["buildings", "roads", "railways", "water", "waterways", "landuse", "pois", "places", "boundaries"]) {
      expect(osmCategoryOf(`osm.${id}`)).toBe(id);
      expect(() => overpassQuery(id as never, [75.8, 26.9, 75.81, 26.91])).not.toThrow();
    }
    expect(osmCategoryOf("sentinel2.truecolour")).toBeNull();
    expect(osmCategoryOf("osm.custom")).toBeNull();
    expect(OSM_CATEGORIES.every((c) => c.maxKm2 > 0)).toBe(true);
  });
  it("keeps only the layer's geometry type", () => {
    const fs = [{ geometry: { type: "Polygon" } }, { geometry: { type: "LineString" } }, { geometry: { type: "Point" } }, { geometry: { type: "MultiPolygon" } }];
    expect(keepGeometry("water", fs)).toHaveLength(2);
    expect(keepGeometry("roads", fs)).toHaveLength(1);
    expect(keepGeometry("places", fs)).toHaveLength(1);
    expect(keepGeometry("custom", fs)).toHaveLength(4);
  });
  it("asks for districts and smaller, not whole countries", () => {
    expect(overpassQuery("boundaries", [0, 0, 1, 1])).toContain('"admin_level"~"^([6-9]|10)$"');
  });
});
