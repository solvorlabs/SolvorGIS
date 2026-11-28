import { readFileSync } from "node:fs";
import { join } from "node:path";
import { type DataSetCatalog, type ProjectDocument, validate } from "@solvor/contracts";
import { describe, expect, it } from "vitest";
import { addBookmark, addGroup, blankProject, drawOrder, exampleProject, findNode, moveNode, parentOf, removeNode, reparentNode, updateNode } from "../src/project";
import { createWorkspace, startAutosave } from "../src/store";
import { compileStyle } from "../src/style";
import { ConflictError, type Transport } from "../src/transport";

const examples = join(import.meta.dirname, "..", "..", "contracts", "examples");
const catalog = JSON.parse(readFileSync(join(examples, "catalog.minimal.json"), "utf8")) as DataSetCatalog;
const doc = JSON.parse(readFileSync(join(examples, "project.example.json"), "utf8")) as ProjectDocument;
const base = catalog.datasets[0] as DataSetCatalog["datasets"][number];
const fullCatalog: DataSetCatalog = {
  ...catalog,
  datasets: [
    ...catalog.datasets,
    { ...base, logicalId: "osm.pois", title: "POIs", geometryType: "point", tiles: { source: "osm", sourceLayer: "pois" } },
    { ...base, logicalId: "osm.roads", title: "Roads", geometryType: "line", tiles: { source: "osm", sourceLayer: "roads" } },
    { ...base, logicalId: "osm.water", title: "Water", tiles: { source: "osm", sourceLayer: "water" } },
    { ...base, logicalId: "sentinel2.truecolour", title: "S2", kind: "raster", tiles: { source: "osm" }, features: undefined, geometryType: undefined },
  ],
};

describe("layer tree", () => {
  it("draws bottom-to-top with group visibility applied", () => {
    const order = drawOrder(doc.layerTree).map((x) => [x.layer.id, x.visible]);
    expect(order).toEqual([["lyr-wms-1", true], ["lyr-user-1", true], ["l-roads", false], ["l-buildings", true], ["l-pois", true]]);
  });
  it("moves within a group and refuses moves past the ends", () => {
    const moved = moveNode(doc.layerTree, "g-base", -1);
    expect(moved.map((n) => n.id)).toEqual(["g-base", "g-poi", "lyr-user-1", "lyr-wms-1"]);
    expect(moveNode(moved, "g-base", -1)).toBe(moved);
  });
  it("reparents layers and refuses group cycles", () => {
    const t = reparentNode(doc.layerTree, "l-roads", "g-poi", 0);
    expect(parentOf(t, "l-roads")?.id).toBe("g-poi");
    expect(reparentNode(doc.layerTree, "g-base", "g-nested", 0)).toBe(doc.layerTree);
    expect(parentOf(reparentNode(doc.layerTree, "l-roads", null, 0), "l-roads")).toBeNull();
  });
  it("updates and removes nodes immutably", () => {
    const t = updateNode(doc.layerTree, "l-buildings", { opacity: 0.25 });
    expect((findNode(t, "l-buildings") as { opacity: number }).opacity).toBe(0.25);
    expect((findNode(doc.layerTree, "l-buildings") as { opacity: number }).opacity).toBe(0.8);
    expect(findNode(removeNode(t, "g-nested"), "l-roads")).toBeUndefined();
    expect(addGroup(t, "New")[0]?.kind).toBe("group");
  });
});

describe("templates and bookmarks produce valid documents", () => {
  it("example, blank and bookmarked documents validate", () => {
    const ex = exampleProject(fullCatalog);
    expect(validate("project", ex)).toEqual([]);
    expect(ex.firstUseTask).toBe("inspect-building");
    expect(validate("project", blankProject(fullCatalog))).toEqual([]);
    const b = addBookmark(ex, "Markt");
    expect(b.bookmarks).toHaveLength(1);
    expect(validate("project", b)).toEqual([]);
  });
});

const fakeTransport = (overrides: Partial<Transport> = {}): Transport => ({
  kind: "hosted",
  offline: false,
  capabilities: { publish: false, snapshot: false, accounts: false },
  resourceUrl: (p) => `https://host/data/${p}`,
  catalog: async () => fullCatalog,
  listProjects: async () => [],
  createProject: async () => { throw new Error("n/a"); },
  openProject: async () => { throw new Error("n/a"); },
  saveProject: async (_id, _doc, base) => base + 1,
  deleteProject: async () => undefined,
  queryFeatures: async () => ({ datasetLogicalId: "", ids: [], truncated: false, candidates: 0, millis: 0 }),
  getFeatures: async () => [],
  sampleElevation: async () => [],
  sampleMemory: async () => null,
  hostStats: async () => null,
  report: async () => undefined,
  ...overrides,
});

describe("style compiler", () => {
  it("emits basemap and user layers with feature-state highlight and visibility", () => {
    const c = compileStyle(fullCatalog, doc, fakeTransport());
    expect(c.style.glyphs).toBe("https://host/data/glyphs/{fontstack}/{range}.pbf");
    expect(String((c.style.sources.osm as { url: string }).url)).toBe("pmtiles://https://host/data/osm-delft.pmtiles");
    const ids = c.style.layers.map((l) => l.id);
    expect(ids[0]).toBe("bm-background");
    expect(ids.indexOf("u-l-pois-circle")).toBeGreaterThan(ids.indexOf("u-l-buildings-fill"));
    const roads = c.style.layers.find((l) => l.id === "u-l-roads-line") as { layout: { visibility: string } };
    expect(roads.layout.visibility).toBe("none");
    expect(JSON.stringify(c.style.layers.find((l) => l.id === "u-l-buildings-fill"))).toContain("feature-state");
    expect(c.layers.find((l) => l.layerId === "l-buildings")?.queryableIds).toEqual(["u-l-buildings-fill"]);
  });
  it("satellite basemap uses the imagery source; unknown datasets are reported", () => {
    const osm = fullCatalog.sources.osm as DataSetCatalog["sources"][string];
    const withImagery: DataSetCatalog = { ...fullCatalog, sources: { ...fullCatalog.sources, imagery: { ...osm, type: "raster", path: "imagery.pmtiles" } } };
    const sat = compileStyle(withImagery, { ...doc, basemap: "satellite" }, fakeTransport());
    expect(sat.style.layers.some((l) => l.id === "bm-imagery")).toBe(true);
    const missing = compileStyle(catalog, doc, fakeTransport());
    expect(missing.missingDatasets).toContain("Shops and amenities");
  });
  it("a package catalog without a source drops only the layers that use it", () => {
    const sources = Object.fromEntries(Object.entries(fullCatalog.sources).filter(([k]) => k !== "overview"));
    const c = compileStyle({ ...fullCatalog, sources } as typeof fullCatalog, doc, fakeTransport());
    const known = new Set(Object.keys(c.style.sources));
    expect(c.style.layers.every((l) => !("source" in l) || known.has(l.source as string))).toBe(true);
    expect(c.style.layers.some((l) => l.id === "u-l-buildings-fill")).toBe(true);
  });

  /** The example project with one layer's style replaced. */
  const restyled = (layerId: string, style: Record<string, unknown>): ProjectDocument => ({
    ...doc,
    layerTree: updateNode(doc.layerTree, layerId, { style: style as never }),
  });
  const layerOf = (c: ReturnType<typeof compileStyle>, id: string) => c.style.layers.find((l) => l.id === id) as Record<string, unknown> & { paint: Record<string, unknown>; layout: Record<string, unknown> };

  it("single symbol: every feature gets the layer colour, with no data-driven expression", () => {
    const c = compileStyle(fullCatalog, restyled("l-buildings", { color: "#2a9d8f", outlineColor: "#1d6f66", renderer: { type: "single" } }), fakeTransport());
    const fill = layerOf(c, "u-l-buildings-fill");
    expect(fill.paint["fill-color"]).toEqual(["case", ["boolean", ["feature-state", "selected"], false], expect.any(String), "#2a9d8f"]);
    expect(layerOf(c, "u-l-buildings-outline").paint["line-color"]).toContain("#1d6f66");
    expect(fill.filter).toBeUndefined();
  });

  it("heatmap: one heatmap layer, count density or the sum of a weight field, with radius and colour ramp", () => {
    const count = compileStyle(fullCatalog, restyled("l-pois", { renderer: { type: "heatmap", radiusPx: 30, intensity: 1.5, ramp: "viridis" } }), fakeTransport());
    const heat = layerOf(count, "u-l-pois-heat");
    expect(heat.type).toBe("heatmap");
    expect(heat.paint["heatmap-weight"]).toBe(1);
    expect(heat.paint["heatmap-radius"]).toBe(30);
    expect(heat.paint["heatmap-intensity"]).toBe(1.5);
    const ramp = heat.paint["heatmap-color"] as unknown[];
    expect(ramp.slice(0, 5)).toEqual(["interpolate", ["linear"], ["heatmap-density"], 0, "rgba(0,0,0,0)"]);
    expect(ramp.length).toBe(5 + 2 * 6);
    expect(count.style.layers.some((l) => l.id === "u-l-pois-circle")).toBe(false);
    const weighted = compileStyle(fullCatalog, restyled("l-pois", { renderer: { type: "heatmap", weightField: "visitors" } }), fakeTransport());
    expect(layerOf(weighted, "u-l-pois-heat").paint["heatmap-weight"]).toEqual(["max", 0, ["to-number", ["get", "visitors"], 0]]);
  });

  it("scale-dependent labels appear only between their zoom levels", () => {
    const c = compileStyle(fullCatalog, restyled("l-roads", { label: { expression: "{name}", minZoom: 15, maxZoom: 18 } }), fakeTransport());
    const label = layerOf(c, "u-l-roads-label");
    expect(label.type).toBe("symbol");
    expect(label.minzoom).toBe(15);
    expect(label.maxzoom).toBe(18);
    expect(label.layout["symbol-placement"]).toBe("line");
    const always = compileStyle(fullCatalog, restyled("l-roads", { label: { expression: "{name}" } }), fakeTransport());
    expect(layerOf(always, "u-l-roads-label").minzoom).toBeUndefined();
    expect(layerOf(always, "u-l-roads-label").maxzoom).toBeUndefined();
  });
});

describe("autosave", () => {
  it("serializes saves, carries the new base revision and reports conflicts", async () => {
    const calls: number[] = [];
    let conflict = false;
    const t = fakeTransport({
      saveProject: async (_id, _d, base) => {
        calls.push(base);
        await new Promise((r) => setTimeout(r, 20));
        if (conflict) throw new ConflictError();
        return base + 1;
      },
    });
    const ws = createWorkspace({ transport: t, catalog: fullCatalog, projectId: doc.id, revision: 5, doc });
    const a = startAutosave(ws, 5);
    ws.getState().update((d) => ({ ...d, name: "one" }));
    await new Promise((r) => setTimeout(r, 10));
    ws.getState().update((d) => ({ ...d, name: "two" }));
    await a.flush();
    await new Promise((r) => setTimeout(r, 60));
    expect(calls).toEqual([5, 6]);
    expect(ws.getState().revision).toBe(7);
    expect(ws.getState().saveState).toBe("saved");
    conflict = true;
    ws.getState().update((d) => ({ ...d, name: "three" }));
    await a.flush();
    expect(ws.getState().saveState).toBe("conflict");
    a.stop();
  });
  it("read-only workspaces never save", async () => {
    let saved = false;
    const ws = createWorkspace({ transport: fakeTransport({ saveProject: async () => ((saved = true), 1) }), catalog: fullCatalog, projectId: "p", revision: 1, doc, readOnly: true });
    const a = startAutosave(ws, 1);
    ws.getState().update((d) => ({ ...d, name: "x" }));
    await a.flush();
    expect(saved).toBe(false);
    a.stop();
  });
});
