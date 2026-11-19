import { describe, expect, it } from "vitest";
import { bearing, formatArea, formatCoordinate, formatDistance, lineLength, parseLocation, polygonArea } from "../src/geo";

// Reference values for the WGS84 ellipsoid (a = 6378137 m, f = 1/298.257223563).
describe("geodesic measurement (WGS84)", () => {
  it("one degree of longitude on the equator is 111 319.4908 m", () => {
    expect(lineLength([[0, 0], [1, 0]])).toBeCloseTo(111319.4908, 3);
  });
  it("one degree of latitude from the equator is 110 574.3886 m", () => {
    expect(lineLength([[0, 0], [0, 1]])).toBeCloseTo(110574.3886, 3);
  });
  it("polyline length is the sum of its geodesic segments", () => {
    expect(lineLength([[0, 0], [1, 0], [1, 1]])).toBeCloseTo(lineLength([[0, 0], [1, 0]]) + lineLength([[1, 0], [1, 1]]), 6);
  });
  it("1°×1° cell at the equator has area 12 308 778 361 m²", () => {
    const { area, perimeter } = polygonArea([[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]);
    expect(area / 1e6).toBeCloseTo(12308.778361, 3);
    expect(perimeter).toBeGreaterThan(4.4e5);
  });
  it("area is orientation independent and degenerate rings are zero", () => {
    const cw = polygonArea([[0, 0], [0, 1], [1, 1], [1, 0]]).area;
    const ccw = polygonArea([[0, 0], [1, 0], [1, 1], [0, 1]]).area;
    expect(cw).toBeCloseTo(ccw, 3);
    expect(polygonArea([[0, 0], [1, 0]]).area).toBe(0);
  });
  it("bearings follow compass convention", () => {
    expect(bearing([4.35, 52], [4.35, 52.1]).bearing).toBeCloseTo(0, 6);
    expect(bearing([0, 0], [1, 0]).bearing).toBeCloseTo(90, 6);
    expect(bearing([0, 0], [0, -1]).bearing).toBeCloseTo(180, 6);
    expect(bearing([0, 0], [-1, 0]).bearing).toBeCloseTo(270, 6);
  });
});

describe("formatting", () => {
  it("formats distances and areas in metric and imperial", () => {
    expect(formatDistance(812.34)).toBe("812.3 m");
    expect(formatDistance(1234.5)).toBe("1.234 km");
    expect(formatDistance(1609.344, "imperial")).toBe("5280 ft");
    expect(formatArea(25_000)).toBe("2.50 ha");
    expect(formatArea(4046.8564224, "imperial")).toBe("1.00 acres");
  });
  it("formats coordinates as DD and DMS", () => {
    expect(formatCoordinate([4.3571, 52.0116])).toBe("52.01160, 4.35710");
    expect(formatCoordinate([4.3571, 52.0116], "dms")).toBe("52°00′41.76″N 4°21′25.56″E");
    expect(formatCoordinate([-0.5, -33.25], "dms")).toBe("33°15′00.00″S 0°30′00.00″W");
  });
});

describe("parseLocation", () => {
  it("reads decimal latitude, longitude", () => {
    expect(parseLocation("52.0116, 4.3571")).toEqual({ kind: "point", lngLat: [4.3571, 52.0116] });
    expect(parseLocation("52.0116 4.3571")).toEqual({ kind: "point", lngLat: [4.3571, 52.0116] });
  });
  it("falls back to longitude, latitude when latitude is impossible, with a note", () => {
    const r = parseLocation("151.2, -33.86");
    expect(r?.kind === "point" && r.lngLat).toEqual([151.2, -33.86]);
    expect(r?.kind === "point" && r.note).toMatch(/longitude, latitude/);
  });
  it("reads named components in either order", () => {
    expect(parseLocation("lon=4.36 lat=52.01")).toEqual({ kind: "point", lngLat: [4.36, 52.01] });
    expect(parseLocation("lat: 52.01, lon: 4.36")).toEqual({ kind: "point", lngLat: [4.36, 52.01] });
  });
  it("reads degrees, minutes and seconds", () => {
    const r = parseLocation(`52°00'41.76"N 4°21'25.56"E`);
    expect(r?.kind).toBe("point");
    if (r?.kind === "point") {
      expect(r.lngLat[0]).toBeCloseTo(4.3571, 6);
      expect(r.lngLat[1]).toBeCloseTo(52.0116, 6);
    }
    const w = parseLocation("33 15 0 S, 0 30 0 W");
    expect(w?.kind === "point" && w.lngLat).toEqual([-0.5, -33.25]);
  });
  it("reads bounding boxes and rejects nonsense", () => {
    expect(parseLocation("bbox 4.30,51.96,4.42,52.05")).toEqual({ kind: "bbox", bounds: [4.3, 51.96, 4.42, 52.05] });
    expect(parseLocation("bbox 4.3,53,4.4,52")).toBeNull();
    expect(parseLocation("buildings")).toBeNull();
    expect(parseLocation("200, 300")).toBeNull();
  });
});
