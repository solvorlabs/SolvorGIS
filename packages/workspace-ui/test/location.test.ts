import { describe, expect, it } from "vitest";
import { formatDistance, formatMinutes } from "../src/data";
import { routeFeatures } from "../src/style";

describe("route summaries", () => {
  it("formats minutes and hours", () => {
    expect(formatMinutes(4.25)).toBe("4.3 min");
    expect(formatMinutes(42.4)).toBe("42 min");
    expect(formatMinutes(65)).toBe("1 h 05 min");
    expect(formatMinutes(Number.NaN)).toBe("—");
  });
  it("formats metres and kilometres", () => {
    expect(formatDistance(850.4)).toBe("850 m");
    expect(formatDistance(1234)).toBe("1.23 km");
    expect(formatDistance(12_440)).toBe("12.4 km");
  });
});

describe("route overlay", () => {
  it("draws reachable legs, unreachable gaps, numbered stops and the chosen place", () => {
    const fc = routeFeatures({
      stops: [
        { lon: 4.35, lat: 52.0, label: "A" },
        { lon: 4.36, lat: 52.01, label: "B" },
        { lon: 4.37, lat: 52.02, label: "C" },
      ],
      legs: [
        { reachable: true, shape: [[4.35, 52.0], [4.36, 52.01]] },
        { reachable: false, shape: [[4.36, 52.01], [4.37, 52.02]] },
      ],
      place: { lon: 4.358, lat: 52.011, label: "Stadhuis" },
    });
    const roles = fc.features.map((f) => f.properties?.role);
    expect(roles).toEqual(["leg", "leg", "stop", "stop", "stop", "place"]);
    expect(fc.features[1]?.properties?.reachable).toBe(false);
    expect(fc.features.filter((f) => f.properties?.role === "stop").map((f) => f.properties?.n)).toEqual(["1", "2", "3"]);
  });
  it("skips legs without a shape", () => {
    const fc = routeFeatures({ stops: [], legs: [{ reachable: true, shape: [] }], place: null });
    expect(fc.features).toHaveLength(0);
  });
});
