/**
 * Compile a project document + data set catalog into a MapLibre style.
 * Basemap layers are prefixed `bm-`; user layers `u-<layerId>-<part>` in layer-tree order.
 * Selection highlight uses feature-state `selected` on the shared vector source, so popup,
 * table and selection all refer to the same stable feature id.
 */
import type { CatalogDataset, DataSetCatalog, MapLayer, ProjectDocument } from "@solvor/contracts";
import type { ExpressionSpecification, LayerSpecification, SourceSpecification, StyleSpecification } from "maplibre-gl";
import { drawOrder } from "./project";
import type { Transport } from "./transport";

export const HIGHLIGHT = "#ffb300";
const FONT_REGULAR = ["Noto Sans Regular"];
const FONT_MEDIUM = ["Noto Sans Medium"];

export interface UserLayerInfo {
  layerId: string;
  datasetLogicalId: string;
  styleLayerIds: string[];
  /** Style layers that render features with ids (queryable for identify/selection). */
  queryableIds: string[];
  sourceLayer?: string;
}

export function datasetOf(catalog: DataSetCatalog, logicalId: string): CatalogDataset | undefined {
  return catalog.datasets.find((d) => d.logicalId === logicalId);
}

function sources(catalog: DataSetCatalog, t: Transport): Record<string, SourceSpecification> {
  const out: Record<string, SourceSpecification> = {};
  for (const [id, s] of Object.entries(catalog.sources)) {
    const url = `pmtiles://${t.resourceUrl(s.path)}`;
    out[id] = s.type === "vector"
      ? { type: "vector", url, attribution: s.attribution, minzoom: s.minzoom, maxzoom: s.maxzoom }
      : { type: "raster", url, tileSize: s.tileSize ?? 256, attribution: s.attribution, minzoom: s.minzoom, maxzoom: s.maxzoom };
  }
  return out;
}

/** Zoom-interpolated road width; `add` widens it (casings). Zoom must stay the top-level input. */
const roadWidth = (scale: number, add = 0): ExpressionSpecification => [
  "interpolate", ["exponential", 1.6], ["zoom"],
  10, ["match", ["get", "class"], ["motorway", "trunk", "primary"], 1.2 * scale + add, ["secondary", "tertiary"], 0.8 * scale + add, 0.3 * scale + add],
  16, ["match", ["get", "class"], ["motorway", "trunk", "primary"], 10 * scale + add, ["secondary", "tertiary"], 8 * scale + add, ["footway", "cycleway", "path", "steps", "track"], 1.5 * scale + add, 5 * scale + add],
];

function overviewLayers(dark: boolean): LayerSpecification[] {
  return [
    { id: "bm-ov-land", type: "fill", source: "overview", "source-layer": "land", maxzoom: 10, paint: { "fill-color": dark ? "#2a2c2e" : "#eae6dd" } },
    { id: "bm-ov-lakes", type: "fill", source: "overview", "source-layer": "lakes", maxzoom: 10, paint: { "fill-color": "#a9c8e2" } },
    { id: "bm-ov-boundaries", type: "line", source: "overview", "source-layer": "boundaries", maxzoom: 10, paint: { "line-color": dark ? "#bbb" : "#8a7f8f", "line-width": 1, "line-dasharray": [3, 2] } },
    { id: "bm-ov-places", type: "symbol", source: "overview", "source-layer": "places", maxzoom: 9,
      layout: { "text-field": ["get", "name"], "text-font": FONT_REGULAR, "text-size": 12 },
      paint: { "text-color": dark ? "#fff" : "#333", "text-halo-color": dark ? "#000" : "#fff", "text-halo-width": 1.2 } },
  ];
}

function labelLayers(dark: boolean): LayerSpecification[] {
  const halo = dark ? "rgba(0,0,0,0.85)" : "#ffffff";
  const ink = dark ? "#ffffff" : "#2f2f2f";
  return [
    { id: "bm-road-labels", type: "symbol", source: "osm", "source-layer": "roads", minzoom: 14,
      filter: ["has", "name"],
      layout: { "symbol-placement": "line", "text-field": ["get", "name"], "text-font": FONT_REGULAR, "text-size": 11 },
      paint: { "text-color": ink, "text-halo-color": halo, "text-halo-width": 1.2 } },
    { id: "bm-place-labels", type: "symbol", source: "osm", "source-layer": "places",
      layout: { "text-field": ["get", "name"], "text-font": FONT_MEDIUM,
        "text-size": ["match", ["get", "class"], ["city", "town"], 16, ["suburb", "village"], 13, 11] },
      paint: { "text-color": ink, "text-halo-color": halo, "text-halo-width": 1.5 } },
  ];
}

function basemapLayers(id: ProjectDocument["basemap"]): LayerSpecification[] {
  if (id === "none") return [{ id: "bm-background", type: "background", paint: { "background-color": "#f6f5f2" } }];
  if (id === "satellite") {
    return [
      { id: "bm-background", type: "background", paint: { "background-color": "#1b1d1f" } },
      ...overviewLayers(true),
      { id: "bm-imagery", type: "raster", source: "imagery", paint: { "raster-fade-duration": 0 } },
      { id: "bm-roads", type: "line", source: "osm", "source-layer": "roads", minzoom: 12, paint: { "line-color": "rgba(255,255,255,0.35)", "line-width": roadWidth(0.5) } },
      ...labelLayers(true),
    ];
  }
  if (id === "terrain") {
    return [
      { id: "bm-background", type: "background", paint: { "background-color": "#efece4" } },
      ...overviewLayers(false),
      { id: "bm-hillshade", type: "raster", source: "hillshade", paint: { "raster-opacity": 0.9, "raster-fade-duration": 0 } },
      { id: "bm-water", type: "fill", source: "osm", "source-layer": "water", paint: { "fill-color": "#9cc3e4", "fill-opacity": 0.85 } },
      { id: "bm-waterways", type: "line", source: "osm", "source-layer": "waterways", paint: { "line-color": "#7fb0db", "line-width": 1 } },
      { id: "bm-roads", type: "line", source: "osm", "source-layer": "roads", paint: { "line-color": "#fffdf7", "line-width": roadWidth(0.6), "line-opacity": 0.9 } },
      ...labelLayers(false),
    ];
  }
  return [
    { id: "bm-background", type: "background", paint: { "background-color": "#f2efe9" } },
    ...overviewLayers(false),
    { id: "bm-landuse", type: "fill", source: "osm", "source-layer": "landuse",
      paint: { "fill-color": ["match", ["get", "class"], ["park", "garden", "grass", "grassland", "recreation_ground", "meadow", "village_green", "common", "pitch", "playground"], "#cfe6bd", ["wood", "forest", "scrub", "nature_reserve"], "#b5d6a2", ["farmland", "farmyard", "orchard", "greenhouse_horticulture"], "#ece7cd", ["industrial", "railway", "commercial", "retail"], "#e7dfe3", ["residential"], "#ece8e1", "#e8e4dc"], "fill-opacity": 0.9 } },
    { id: "bm-water", type: "fill", source: "osm", "source-layer": "water", paint: { "fill-color": "#a8cbe8" } },
    { id: "bm-waterways", type: "line", source: "osm", "source-layer": "waterways", paint: { "line-color": "#93bde2", "line-width": ["interpolate", ["linear"], ["zoom"], 12, 0.5, 17, 3] } },
    { id: "bm-railways", type: "line", source: "osm", "source-layer": "railways", paint: { "line-color": "#9a9aa5", "line-width": 1.4, "line-dasharray": [3, 2] } },
    { id: "bm-roads-casing", type: "line", source: "osm", "source-layer": "roads", minzoom: 13, layout: { "line-cap": "round", "line-join": "round" },
      paint: { "line-color": "#d6cec2", "line-width": roadWidth(1, 1.5) } },
    { id: "bm-roads", type: "line", source: "osm", "source-layer": "roads", layout: { "line-cap": "round", "line-join": "round" },
      paint: { "line-color": ["match", ["get", "class"], ["motorway", "trunk", "primary", "motorway_link", "trunk_link", "primary_link"], "#f6c97a", ["footway", "cycleway", "path", "steps", "track", "pedestrian"], "#f7f4ee", "#ffffff"], "line-width": roadWidth(1) } },
    { id: "bm-buildings", type: "fill", source: "osm", "source-layer": "buildings", minzoom: 13, paint: { "fill-color": "#ddd5cb", "fill-opacity": 0.75 } },
    ...labelLayers(false),
  ];
}

const selected: ExpressionSpecification = ["boolean", ["feature-state", "selected"], false];

function userLayers(l: MapLayer, d: CatalogDataset, visible: boolean): { specs: LayerSpecification[]; info: UserLayerInfo } {
  const st = { ...(d.defaultStyle ?? {}), ...(l.style ?? {}) };
  const vis = visible ? "visible" : "none";
  const p = `u-${l.id}`;
  const specs: LayerSpecification[] = [];
  const queryable: string[] = [];
  const op = l.opacity;
  if (d.kind === "raster" && d.tiles) {
    specs.push({ id: `${p}-raster`, type: "raster", source: d.tiles.source, layout: { visibility: vis }, paint: { "raster-opacity": op, "raster-fade-duration": 0 } });
  } else if (d.tiles?.sourceLayer) {
    const base = { source: d.tiles.source, "source-layer": d.tiles.sourceLayer, layout: { visibility: vis } } as const;
    const color = st.color ?? "#3388cc";
    if (d.geometryType === "polygon") {
      specs.push({ id: `${p}-fill`, type: "fill", ...base, paint: { "fill-color": ["case", selected, HIGHLIGHT, color], "fill-opacity": ["case", selected, Math.max(0.85, op), 0.75 * op] } });
      specs.push({ id: `${p}-line`, type: "line", ...base, paint: { "line-color": ["case", selected, "#b57a00", st.outlineColor ?? color], "line-width": ["case", selected, 2.5, 0.8], "line-opacity": op } });
      queryable.push(`${p}-fill`);
    } else if (d.geometryType === "line") {
      const w = st.width ?? 2;
      specs.push({ id: `${p}-line`, type: "line", ...base, layout: { ...base.layout, "line-cap": "round", "line-join": "round" },
        paint: { "line-color": ["case", selected, HIGHLIGHT, color], "line-width": ["case", selected, w + 3, w], "line-opacity": op } });
      queryable.push(`${p}-line`);
    } else {
      const r = st.radius ?? 4;
      specs.push({ id: `${p}-circle`, type: "circle", ...base,
        paint: { "circle-color": ["case", selected, HIGHLIGHT, color], "circle-radius": ["case", selected, r + 3, r], "circle-stroke-color": "#ffffff", "circle-stroke-width": 1.2, "circle-opacity": op, "circle-stroke-opacity": op } });
      queryable.push(`${p}-circle`);
    }
    if (st.labels && d.titleAttribute) {
      specs.push({ id: `${p}-label`, type: "symbol", ...base,
        layout: { ...base.layout, "text-field": ["get", d.titleAttribute], "text-font": FONT_REGULAR, "text-size": 11, "text-offset": [0, d.geometryType === "point" ? 1.1 : 0], "text-anchor": d.geometryType === "point" ? "top" : "center", "text-optional": true },
        paint: { "text-color": "#2b2b2b", "text-halo-color": "#ffffff", "text-halo-width": 1.3, "text-opacity": op } });
    }
  }
  return {
    specs,
    info: { layerId: l.id, datasetLogicalId: d.logicalId, styleLayerIds: specs.map((s) => s.id), queryableIds: queryable, sourceLayer: d.tiles?.sourceLayer },
  };
}

const DRAW_LAYERS: LayerSpecification[] = [
  { id: "draw-fill", type: "fill", source: "draw", filter: ["==", ["geometry-type"], "Polygon"], paint: { "fill-color": "#1f6feb", "fill-opacity": 0.12 } },
  { id: "draw-line", type: "line", source: "draw", paint: { "line-color": "#1f6feb", "line-width": 2, "line-dasharray": [2, 1.5] } },
  { id: "draw-points", type: "circle", source: "draw", filter: ["==", ["geometry-type"], "Point"], paint: { "circle-radius": 4.5, "circle-color": "#ffffff", "circle-stroke-color": "#1f6feb", "circle-stroke-width": 2 } },
];

export interface CompiledStyle {
  style: StyleSpecification;
  layers: UserLayerInfo[];
  missingDatasets: string[];
}

export function compileStyle(catalog: DataSetCatalog, doc: ProjectDocument, t: Transport): CompiledStyle {
  const layers: LayerSpecification[] = [...basemapLayers(doc.basemap)];
  const infos: UserLayerInfo[] = [];
  const missing: string[] = [];
  for (const { layer, visible } of drawOrder(doc.layerTree)) {
    const d = datasetOf(catalog, layer.source.datasetLogicalId);
    if (!d) {
      missing.push(layer.name);
      continue;
    }
    const { specs, info } = userLayers(layer, d, visible);
    layers.push(...specs);
    infos.push(info);
  }
  layers.push(...DRAW_LAYERS);
  return {
    style: {
      version: 8,
      glyphs: t.resourceUrl(catalog.glyphs),
      sprite: t.resourceUrl(catalog.sprite),
      sources: { ...sources(catalog, t), draw: { type: "geojson", data: { type: "FeatureCollection", features: [] } } },
      layers,
    },
    layers: infos,
    missingDatasets: missing,
  };
}
