/** Basemap plans, provider style merging, offline download planning and guides. */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { DataSetCatalog, ProjectDocument } from "@solvor/contracts";
import type { StyleSpecification } from "maplibre-gl";
import { describe, expect, it } from "vitest";
import {
  DEFAULT_PROVIDER,
  PROVIDERS,
  basemapPlan,
  bestMaxZoom,
  choiceFor,
  estimateDownload,
  genericVectorStyle,
  imageryLabels,
  loadBaseStyle,
  planKey,
  prefixStyle,
  tileCount,
  withHillshade,
} from "../src/basemaps";
import { schemaOf } from "../src/components/Basemaps";
import { GUIDES } from "../src/guides";
import { compileStyle } from "../src/style";

const examples = join(import.meta.dirname, "..", "..", "contracts", "examples");
const catalog = JSON.parse(readFileSync(join(examples, "catalog.minimal.json"), "utf8")) as DataSetCatalog;
const doc = JSON.parse(readFileSync(join(examples, "project.example.json"), "utf8")) as ProjectDocument;
const plain: ProjectDocument = { ...doc, basemap: "street", basemaps: undefined };
const area = { id: "a1", kind: "street" as const, provider: "openfreemap-liberty", name: "Centre", bbox: [4.3, 51.9, 4.4, 52.1] as [number, number, number, number], minzoom: 0, maxzoom: 14, fileId: "bmf-1" };

describe("basemap plan", () => {
  it("is online by default, with the default provider", () => {
    const p = basemapPlan(plain, { online: true });
    expect(p.mode).toBe("online");
    expect(p.mode === "online" && p.provider.id).toBe(DEFAULT_PROVIDER.street);
  });
  it("falls back to an offline area, then to the installed data, without a connection", () => {
    expect(basemapPlan(plain, { online: false })).toEqual({ mode: "installed", kind: "street", reason: "offline" });
    const withArea: ProjectDocument = { ...plain, basemaps: { offline: [area] } };
    expect(basemapPlan(withArea, { online: false }).mode).toBe("offline-area");
    expect(basemapPlan(withArea, { online: true }).mode).toBe("online");
  });
  it("keeps automated sessions on the installed data and honours 'device only'", () => {
    expect(basemapPlan(plain, { online: true, automated: true })).toMatchObject({ mode: "installed", reason: "automated" });
    const device: ProjectDocument = { ...plain, basemaps: { street: { provider: "openfreemap-positron", source: "device" } } };
    expect(basemapPlan(device, { online: true })).toMatchObject({ mode: "installed", reason: "device" });
  });
  it("uses the chosen provider per kind and ignores one of another kind", () => {
    const d: ProjectDocument = { ...plain, basemap: "terrain", basemaps: { terrain: { provider: "openfreemap-liberty-hillshade" }, street: { provider: "eox-s2cloudless-2016" } } };
    expect(choiceFor(d, "terrain").provider.id).toBe("openfreemap-liberty-hillshade");
    expect(choiceFor(d, "street").provider.id).toBe(DEFAULT_PROVIDER.street);
  });
  it("draws custom basemaps, and reports unknown or offline-only ones", () => {
    const c = { id: "x", name: "Ortho", type: "xyz" as const, url: "https://t/{z}/{x}/{y}.png", attribution: "© City" };
    const d: ProjectDocument = { ...plain, basemap: "custom:x", basemaps: { custom: [c] } };
    expect(basemapPlan(d, { online: true })).toEqual({ mode: "custom", basemap: c });
    expect(basemapPlan(d, { online: false })).toEqual({ mode: "missing", name: "Ortho" });
    expect(basemapPlan({ ...d, basemap: "custom:gone" }, { online: true })).toEqual({ mode: "missing", name: "gone" });
    expect(planKey(basemapPlan(d, { online: true }))).toContain("custom:");
  });
  it("lists only free providers with terms, and offline limits where allowed", () => {
    for (const p of PROVIDERS) {
      expect(p.attribution.length).toBeGreaterThan(10);
      expect(p.termsUrl).toMatch(/^https:\/\//);
    }
    expect(PROVIDERS.filter((p) => p.by === "VersaTiles").every((p) => !p.offline)).toBe(true);
    expect(PROVIDERS.find((p) => p.id === "openfreemap-liberty")?.offline).toMatchObject({ maxTiles: 3000, parallel: 4 });
  });
});

describe("provider styles", () => {
  const style: StyleSpecification = {
    version: 8,
    glyphs: "fonts/{fontstack}/{range}.pbf",
    sprite: "https://p.example/sprites/a",
    sources: { openmaptiles: { type: "vector", url: "https://p.example/planet" }, extra: { type: "raster", tiles: ["tiles/{z}/{x}/{y}.png"], tileSize: 256 } },
    layers: [
      { id: "bg", type: "background", paint: { "background-color": "#fff" } },
      { id: "water", type: "fill", source: "openmaptiles", "source-layer": "water" },
      { id: "road", type: "line", source: "openmaptiles", "source-layer": "transportation" },
      { id: "city", type: "symbol", source: "openmaptiles", "source-layer": "place", layout: { "text-field": "{name}", "icon-image": "dot" } },
      { id: "shield", type: "symbol", source: "openmaptiles", "source-layer": "transportation_name", layout: { "text-field": "{ref}" } },
      { id: "poi", type: "symbol", source: "openmaptiles", "source-layer": "poi", layout: { "text-field": "{name}" } },
      { id: "gone", type: "fill", source: "missing" },
    ],
  };
  it("prefixes ids, resolves relative addresses and attaches attribution", () => {
    const b = prefixStyle(style, "https://p.example/styles/liberty", "© P");
    expect(Object.keys(b.sources)).toEqual(["ob-openmaptiles", "ob-extra"]);
    expect((b.sources["ob-extra"] as { tiles: string[] }).tiles[0]).toBe("https://p.example/styles/tiles/{z}/{x}/{y}.png");
    expect(b.glyphs).toBe("https://p.example/styles/fonts/{fontstack}/{range}.pbf");
    expect(b.layers.map((l) => l.id)).toEqual(["ob-bg", "ob-water", "ob-road", "ob-city", "ob-shield", "ob-poi"]);
    expect(b.layers.every((l) => !("source" in l) || String((l as { source: string }).source).startsWith("ob-"))).toBe(true);
    expect((b.sources["ob-openmaptiles"] as { attribution: string }).attribution).toBe("© P");
  });
  it("puts hillshade under water, roads and labels", () => {
    const b = prefixStyle(style, "https://p.example/s", "© P");
    withHillshade(b, { type: "raster-dem", tiles: ["https://dem/{z}/{x}/{y}.png"], encoding: "terrarium" });
    expect(b.layers.map((l) => l.id).slice(0, 3)).toEqual(["ob-bg", "ob-hillshade", "ob-water"]);
    expect(b.sources["ob-dem"]).toBeDefined();
  });
  it("keeps only name labels, without icons, for imagery", () => {
    const l = imageryLabels(style, "https://p.example/s", "© P");
    expect(l.layers.map((x) => x.id)).toEqual(["ob-lbl-city"]);
    expect((l.layers[0] as { layout: Record<string, unknown> }).layout["icon-image"]).toBeUndefined();
    expect(Object.keys(l.sources)).toEqual(["ob-lbl-openmaptiles"]);
  });
  it("draws unknown vector layouts with a neutral style", () => {
    const layers = genericVectorStyle("ob-custom", ["parcels", "roads"]);
    expect(layers.filter((l) => l.type === "fill").length).toBe(2);
    expect(schemaOf(["water", "transportation", "place"])).toBe("openmaptiles");
    expect(schemaOf(["earth", "roads", "places"])).toBe("protomaps");
    expect(schemaOf(["parcels"])).toBe("other");
  });
  it("loads the Protomaps style for a custom vector archive", async () => {
    const url = "https://maps.example/tiles.pmtiles";
    const plan = {
      mode: "custom",
      basemap: { id: "custom", name: "Custom map", type: "pmtiles", url, schema: "protomaps", attribution: "© City" },
    } as const;
    const transport = { kind: "local", offline: false } as never;
    const base = await loadBaseStyle(plan, { projectId: "p", transport });
    expect(base).toMatchObject({
      attribution: "© City",
      sources: { "ob-custom": { type: "vector", url: `pmtiles://${url}` } },
      glyphs: "https://protomaps.github.io/basemaps-assets/fonts/{fontstack}/{range}.pbf",
      sprite: "https://protomaps.github.io/basemaps-assets/sprites/v4/light",
    });
    expect(base?.layers.some((layer) => layer.id.startsWith("ob-roads"))).toBe(true);
  });
  it("replaces the installed basemap in the compiled workspace style", () => {
    const t = { kind: "local", offline: false, resourceUrl: (p: string) => `http://x/${p}` } as never;
    const base = { key: "online:x", attribution: "© P", ...prefixStyle(style, "https://p.example/s", "© P") };
    const s = compileStyle(catalog, plain, t, { projectId: "p", datasets: {}, base }).style;
    expect(s.layers.some((l) => l.id.startsWith("bm-"))).toBe(false);
    expect(s.layers[0]?.id).toBe("ob-bg");
    expect(s.glyphs).toMatch(/^sgisfont:\/\//);
    expect(s.sprite).toBe("https://p.example/sprites/a");
    // Without a loaded basemap the installed one is drawn; a custom one draws nothing yet.
    const installed = compileStyle(catalog, plain, t, { projectId: "p", datasets: {} }).style;
    expect(installed.layers.some((l) => l.id.startsWith("bm-"))).toBe(true);
    const custom = compileStyle(catalog, { ...plain, basemap: "custom:x" }, t, { projectId: "p", datasets: {} }).style;
    expect(custom.layers.filter((l) => l.id.startsWith("bm-")).map((l) => l.id)).toEqual(["bm-background"]);
  });
});

describe("offline download planning", () => {
  const delft: [number, number, number, number] = [4.33, 51.99, 4.39, 52.03];
  it("counts tiles per zoom", () => {
    expect(tileCount(delft, 0, 0)).toBe(1);
    expect(tileCount(delft, 0, 3)).toBe(4);
    expect(tileCount([-180, -85, 180, 85], 2, 2)).toBe(16);
  });
  it("picks the most detail within the provider's limits", () => {
    const limits = { maxTiles: 3000, maxBytes: 50 << 20, parallel: 4, maxZoom: 14 };
    expect(bestMaxZoom("street", delft, limits)).toBe(14);
    const country: [number, number, number, number] = [3.3, 50.7, 7.3, 53.6];
    const z = bestMaxZoom("street", country, limits);
    expect(z).toBeLessThan(14);
    expect(estimateDownload("street", country, 0, z).tiles).toBeLessThanOrEqual(3000);
    expect(estimateDownload("street", country, 0, z + 1).tiles > 3000 || estimateDownload("street", country, 0, z + 1).bytes > limits.maxBytes).toBe(true);
    expect(estimateDownload("terrain", delft, 0, 14).tiles).toBeGreaterThan(estimateDownload("street", delft, 0, 14).tiles);
  });
});

describe("guides", () => {
  it("cover every bring-your-own feature with steps", () => {
    const ids = GUIDES.map((g) => g.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const id of ["basemaps", "basemaps-offline", "basemaps-custom", "add-files", "add-link", "services", "imagery", "georef", "weather", "terrain", "packages"]) expect(ids).toContain(id);
    for (const g of GUIDES) {
      expect(g.steps.length).toBeGreaterThanOrEqual(2);
      expect(g.where.length).toBeGreaterThan(3);
    }
  });
});
