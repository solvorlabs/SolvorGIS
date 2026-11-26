/** Online services used outside the installed region, and the print frame of the on-screen basemap. */
import { describe, expect, it } from "vitest";
import type { PrintLayout } from "@solvor/contracts";
import { assembleRings, basemapProperties, boxKm2, onlineAllowed, osmToGeoJSON, outsideRegion, overpassQuery, pickBasemapFeature, samplePoints, terrariumHeight, zoomForBox } from "../src/online";
import { frameBounds } from "../src/printBasemap";
import { GUIDES } from "../src/guides";

describe("when online services are used", () => {
  it("needs a connection, a host that is not offline, and no automated session", () => {
    expect(onlineAllowed({ network: true, transport: { offline: false } })).toBe(true);
    expect(onlineAllowed({ network: false, transport: { offline: false } })).toBe(false);
    expect(onlineAllowed({ network: true, transport: { offline: true } })).toBe(false);
  });
  it("knows when a point is outside the installed region", () => {
    const delft = [4.3, 51.96, 4.42, 52.05];
    expect(outsideRegion([4.36, 52.01], delft)).toBe(false);
    expect(outsideRegion([77.2, 28.6], delft)).toBe(true);
  });
});

describe("OpenStreetMap data", () => {
  it("asks Overpass for the category in the box (south, west, north, east)", () => {
    const q = overpassQuery("buildings", [4.35, 52.0, 4.36, 52.01]);
    expect(q).toContain('way["building"](52.000000,4.350000,52.010000,4.360000)');
    expect(q).toMatch(/out geom;$/);
    expect(overpassQuery("custom", [0, 0, 1, 1], "amenity=school")).toContain('node["amenity"="school"]');
    expect(overpassQuery("custom", [0, 0, 1, 1], "shop")).toContain('way["shop"]');
    expect(() => overpassQuery("custom", [0, 0, 1, 1], 'x"];out;')).toThrow();
  });
  it("turns nodes, ways and multipolygons into GeoJSON", () => {
    const sq = [{ lat: 0, lon: 0 }, { lat: 0, lon: 1 }, { lat: 1, lon: 1 }, { lat: 1, lon: 0 }, { lat: 0, lon: 0 }];
    const fc = osmToGeoJSON([
      { type: "node", id: 1, lat: 52, lon: 4, tags: { amenity: "cafe", name: "Koffie" } },
      { type: "node", id: 2, lat: 52, lon: 4 },
      { type: "way", id: 3, tags: { building: "yes" }, geometry: sq },
      { type: "way", id: 4, tags: { highway: "residential" }, geometry: sq },
      {
        type: "relation",
        id: 5,
        tags: { type: "multipolygon", natural: "water" },
        members: [
          { type: "way", role: "outer", geometry: [{ lat: 0, lon: 0 }, { lat: 0, lon: 10 }, { lat: 10, lon: 10 }] },
          { type: "way", role: "outer", geometry: [{ lat: 10, lon: 10 }, { lat: 10, lon: 0 }, { lat: 0, lon: 0 }] },
          { type: "way", role: "inner", geometry: [{ lat: 2, lon: 2 }, { lat: 2, lon: 3 }, { lat: 3, lon: 3 }, { lat: 2, lon: 2 }] },
        ],
      },
    ]);
    const types = fc.features.map((f) => (f.geometry as { type: string }).type);
    expect(types).toEqual(["Point", "Polygon", "LineString", "MultiPolygon"]);
    expect((fc.features[0]?.properties as Record<string, unknown>).osm_id).toBe("node/1");
    const mp = fc.features[3]?.geometry as { coordinates: number[][][][] };
    expect(mp.coordinates).toHaveLength(1);
    expect(mp.coordinates[0]).toHaveLength(2);
  });
  it("joins way pieces into closed rings, in either direction", () => {
    const rings = assembleRings([
      [[0, 0], [1, 0]],
      [[1, 1], [1, 0]],
      [[1, 1], [0, 1], [0, 0]],
    ]);
    expect(rings).toHaveLength(1);
    expect(rings[0]?.[0]).toEqual(rings[0]?.at(-1));
    expect(assembleRings([[[0, 0], [1, 0]]])).toEqual([]);
  });
  it("measures the view area", () => {
    expect(boxKm2([4.35, 52.0, 4.36, 52.01])).toBeCloseTo(0.76, 1);
  });
});

describe("elevation and places", () => {
  it("decodes Terrarium pixels", () => {
    expect(terrariumHeight(128, 0, 0)).toBe(0);
    expect(terrariumHeight(128, 100, 128)).toBe(100.5);
    expect(terrariumHeight(127, 255, 0)).toBe(-1);
  });
  it("samples a line at the interval, ending at its last point", () => {
    const pts = samplePoints([[4.35, 52.0], [4.36, 52.0]], 100);
    expect(pts[0]?.distanceM).toBe(0);
    expect(pts.length).toBeGreaterThan(6);
    expect(pts.at(-1)?.p).toEqual([4.36, 52.0]);
    expect(samplePoints([[0, 0], [10, 0]], 1, 50).length).toBeLessThanOrEqual(52);
  });
  it("zooms to show an area", () => {
    expect(zoomForBox([4.3, 51.96, 4.42, 52.05])).toBeGreaterThan(11);
    expect(zoomForBox([-10, 35, 30, 60])).toBeLessThan(6);
  });
  it("shows the useful basemap feature and attributes", () => {
    const f = pickBasemapFeature([
      { sourceLayer: "landuse", properties: { class: "residential" } },
      { sourceLayer: "building", properties: { render_height: 12 } },
      { sourceLayer: "poi", properties: { name: "Museum", class: "museum" } },
    ]);
    expect(f?.sourceLayer).toBe("poi");
    expect(basemapProperties({ name: "A", "name:en": "A", "name:de": "B", name_int: "A", class: "x" })).toEqual({ name: "A", "name:en": "A", class: "x" });
  });
});

describe("print frame", () => {
  it("matches the print scene's Web Mercator bounds, rotation included", () => {
    const layout = { page: { widthMm: 297, heightMm: 210 }, map: { center: [4.3585, 52.0116], scale: 5000, bearing: 0, margins: [15, 10, 15, 10] } } as unknown as PrintLayout;
    const b = frameBounds(layout);
    // Frame 277 × 180 mm at 1:5000, Mercator scale factor 1/cos(52.0116°).
    const mpp = 5000 / 1000 / Math.cos((52.0116 * Math.PI) / 180);
    expect(b[2] - b[0]).toBeCloseTo(277 * mpp, 6);
    expect(b[3] - b[1]).toBeCloseTo(180 * mpp, 6);
    const rotated = frameBounds({ ...layout, map: { ...(layout as unknown as { map: object }).map, bearing: 90 } } as unknown as PrintLayout);
    expect(rotated[2] - rotated[0]).toBeCloseTo(180 * mpp, 6);
  });
});

describe("guides", () => {
  it("cover data from OpenStreetMap and working outside the region", () => {
    expect(GUIDES.map((g) => g.id)).toEqual(expect.arrayContaining(["osm-data", "anywhere"]));
  });
});
