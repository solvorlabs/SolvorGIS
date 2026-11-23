import { describe, expect, it } from "vitest";

const store = new Map<string, string>();
Object.assign(globalThis, {
  localStorage: { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => store.set(k, v), removeItem: (k: string) => store.delete(k) },
});
const { setTourHidden, tourHidden } = await import("../src/components/Tour");

describe("product tour preference", () => {
  it("shows the tour by default", () => {
    store.clear();
    expect(tourHidden()).toBe(false);
  });
  it("remembers 'Don't show the tour when Solvor GIS starts' and can turn it back on", () => {
    setTourHidden(true);
    expect(store.get("solvor.tour.hidden")).toBe("1");
    expect(tourHidden()).toBe(true);
    setTourHidden(false);
    expect(store.has("solvor.tour.hidden")).toBe(false);
    expect(tourHidden()).toBe(false);
  });
});
