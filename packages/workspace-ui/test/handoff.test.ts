import type { DataSetCatalog, ProjectDocument } from "@solvor/contracts";
import { describe, expect, it } from "vitest";
import { legendEntries } from "../src/cartography";
import { legendSvg, projectAttribution, projectLegend, styleDocument } from "../src/handoff";
import { exampleProject } from "../src/project";

const catalog = {
  id: "fixture",
  version: "1",
  region: { name: "Delft, Netherlands", center: [4.36, 52.01], zoom: 13 },
  sources: { osm: { attribution: "© OpenStreetMap contributors" }, imagery: { attribution: "Contains modified Copernicus Sentinel data 2025" } },
  datasets: [
    { logicalId: "osm.buildings", title: "Buildings", kind: "vector", geometryType: "polygon", attribution: "© OpenStreetMap contributors", features: { path: "b.gpkg", layer: "b" }, attributes: [{ name: "class", type: "string" }] },
    { logicalId: "osm.pois", title: "Shops and amenities", kind: "vector", geometryType: "point", attribution: "© OpenStreetMap contributors" },
    { logicalId: "osm.water", title: "Water bodies", kind: "vector", geometryType: "polygon", attribution: "© OpenStreetMap contributors" },
    { logicalId: "sentinel2.truecolour", title: "Sentinel-2", kind: "raster", attribution: "Contains modified Copernicus Sentinel data 2025" },
  ],
} as unknown as DataSetCatalog;

function withRenderer(doc: ProjectDocument): ProjectDocument {
  const walk = (ns: ProjectDocument["layerTree"]): ProjectDocument["layerTree"] =>
    ns.map((n) =>
      n.kind === "group"
        ? { ...n, children: walk(n.children) }
        : n.source.datasetLogicalId === "osm.buildings"
          ? { ...n, style: { renderer: { type: "categorized", field: "class", categories: [{ value: "house", color: "#e41a1c" }, { value: "apartments", label: "Flats", color: "#377eb8" }] } } }
          : n,
    ) as ProjectDocument["layerTree"];
  return { ...doc, layerTree: walk(doc.layerTree) };
}

describe("publish and download handoffs", () => {
  const doc = withRenderer(exampleProject(catalog));
  const ctx = { doc, catalog, datasets: {} };

  it("derives the legend from the same classes as the map, top layer first, visible only", () => {
    const groups = projectLegend(ctx);
    expect(groups.map((g) => g.name)).toEqual(["Shops and amenities", "Buildings", "Water bodies"]);
    const b = groups.find((g) => g.name === "Buildings");
    const r = (doc.layerTree[1] as { children: Array<{ style?: { renderer?: never } }> }).children[0]?.style?.renderer;
    expect(b?.entries).toEqual(legendEntries(r, "Buildings", "polygon", "#3388cc"));
    expect(b?.entries.map((e) => e.label)).toEqual(["house", "Flats", "Other", "No data"]);
  });

  it("collects attribution from the basemap and visible layers without duplicates", () => {
    // The installed basemap's sources (used for print and offline) and the online provider's.
    expect(projectAttribution(ctx)).toEqual(["© OpenStreetMap contributors", "OpenFreeMap © OpenMapTiles Data from OpenStreetMap"]);
    expect(projectAttribution({ ...ctx, doc: { ...doc, basemap: "satellite" } })).toEqual([
      "Contains modified Copernicus Sentinel data 2025",
      "© OpenStreetMap contributors",
      "Sentinel-2 cloudless 2016 by EOX IT Services GmbH (contains modified Copernicus Sentinel data 2016), CC BY 4.0",
    ]);
    const custom = { ...doc, basemap: "custom:a", basemaps: { custom: [{ id: "a", name: "Ortho", type: "xyz" as const, url: "https://t/{z}/{x}/{y}.jpg", attribution: "© City" }] } };
    expect(projectAttribution({ ...ctx, doc: custom })).toEqual(["© City", "© OpenStreetMap contributors"]);
  });

  it("writes a style document and a legend SVG with escaped text", () => {
    const s = styleDocument(ctx) as { format: string; layers: Array<{ name: string; style: unknown }>; attribution: string[] };
    expect(s.format).toBe("solvor-style");
    expect(s.layers.find((l) => l.name === "Buildings")?.style).toBeTruthy();
    const svg = legendSvg("Delft <example> & co", projectLegend(ctx), projectAttribution(ctx));
    expect(svg.startsWith("<?xml")).toBe(true);
    expect(svg).toContain("Delft &lt;example&gt; &amp; co");
    expect(svg).toContain(">Flats</text>");
    expect(svg).toContain("© OpenStreetMap contributors");
  });

  it("example project carries a chart, dashboard, layout and comparison that reference its layers", () => {
    const ids = new Set<string>();
    const walk = (ns: ProjectDocument["layerTree"]) => ns.forEach((n) => (ids.add(n.id), n.kind === "group" && walk(n.children)));
    walk(doc.layerTree);
    expect(doc.charts?.every((c) => ids.has(c.layerId))).toBe(true);
    expect(doc.dashboards?.[0]?.widgets.find((w) => w.kind === "chart")?.chartId).toBe(doc.charts?.[0]?.id);
    expect(doc.layouts?.[0]?.page).toMatchObject({ preset: "A4", widthMm: 297, heightMm: 210 });
    expect(doc.comparison?.right?.layers?.every((l) => ids.has(l))).toBe(true);
  });
});
