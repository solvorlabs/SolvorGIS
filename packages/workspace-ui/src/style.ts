/**
 * Compile a project document + data set catalog into a MapLibre style.
 * Basemap layers are prefixed `bm-`; user layers `u-<layerId>-<part>` in layer-tree order.
 * Selection highlight uses feature-state `selected` on the shared vector source, so popup,
 * table and selection all refer to the same stable feature id.
 */
import type { CatalogDataset, DataSetCatalog, MapLayer, ProjectDocument, ServiceSource } from "@solvor/contracts";
import { currentFrame, overlaps, timeFilter } from "./time";
import type { DatasetRecord } from "./data";
import type { ExpressionSpecification, LayerSpecification, SourceSpecification, StyleSpecification } from "maplibre-gl";
import { drawOrder } from "./project";
import type { Transport } from "./transport";

export const HIGHLIGHT = "#ffb300";
const FONT_REGULAR = ["Noto Sans Regular"];
const FONT_MEDIUM = ["Noto Sans Medium"];

export interface UserLayerInfo {
  layerId: string;
  kind: "public" | "user" | "service";
  /** Public catalog dataset id, or `user:<datasetId>` / `service:<layerId>`. */
  datasetLogicalId: string;
  userDatasetId?: string;
  /** Style source id (feature-state highlight lives on this source). */
  sourceId?: string;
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
    info: { layerId: l.id, kind: "public", datasetLogicalId: d.logicalId, sourceId: d.tiles?.source, styleLayerIds: specs.map((s) => s.id), queryableIds: queryable, sourceLayer: d.tiles?.sourceLayer },
  };
}

const DRAW_LAYERS: LayerSpecification[] = [
  { id: "draw-fill", type: "fill", source: "draw", filter: ["==", ["geometry-type"], "Polygon"], paint: { "fill-color": "#1f6feb", "fill-opacity": 0.12 } },
  { id: "draw-line", type: "line", source: "draw", paint: { "line-color": "#1f6feb", "line-width": 2, "line-dasharray": [2, 1.5] } },
  { id: "draw-points", type: "circle", source: "draw", filter: ["==", ["geometry-type"], "Point"], paint: { "circle-radius": 4.5, "circle-color": "#ffffff", "circle-stroke-color": "#1f6feb", "circle-stroke-width": 2 } },
];

/** Phase 6: route legs (unreachable legs dashed), numbered stops and the chosen place. */
const ROUTE_LAYERS: LayerSpecification[] = [
  { id: "route-casing", type: "line", source: "route", filter: ["==", ["get", "role"], "leg"], layout: { "line-cap": "round", "line-join": "round" }, paint: { "line-color": "#ffffff", "line-width": 8, "line-opacity": 0.9 } },
  { id: "route-line", type: "line", source: "route", filter: ["all", ["==", ["get", "role"], "leg"], ["==", ["get", "reachable"], true]], layout: { "line-cap": "round", "line-join": "round" }, paint: { "line-color": "#6a3fd1", "line-width": 5 } },
  { id: "route-gap", type: "line", source: "route", filter: ["all", ["==", ["get", "role"], "leg"], ["==", ["get", "reachable"], false]], paint: { "line-color": "#c62828", "line-width": 3, "line-dasharray": [1.5, 1.5] } },
  { id: "route-place", type: "circle", source: "route", filter: ["==", ["get", "role"], "place"], paint: { "circle-radius": 9, "circle-color": "#e8590c", "circle-stroke-color": "#ffffff", "circle-stroke-width": 2.5 } },
  { id: "route-stops", type: "circle", source: "route", filter: ["==", ["get", "role"], "stop"], paint: { "circle-radius": 10, "circle-color": "#6a3fd1", "circle-stroke-color": "#ffffff", "circle-stroke-width": 2 } },
  { id: "route-stop-labels", type: "symbol", source: "route", filter: ["==", ["get", "role"], "stop"], layout: { "text-field": ["get", "n"], "text-font": FONT_REGULAR, "text-size": 11, "text-allow-overlap": true, "text-ignore-placement": true }, paint: { "text-color": "#ffffff" } },
];

/** GeoJSON for the route overlay source. */
export function routeFeatures(o: { stops: Array<{ lon: number; lat: number; label: string }>; legs: Array<{ shape: Array<[number, number]>; reachable: boolean }>; place: { lon: number; lat: number; label: string } | null }): GeoJSON.FeatureCollection {
  const features: GeoJSON.Feature[] = [];
  for (const l of o.legs) {
    if (l.shape.length > 1) features.push({ type: "Feature", properties: { role: "leg", reachable: l.reachable }, geometry: { type: "LineString", coordinates: l.shape } });
  }
  o.stops.forEach((s, i) => features.push({ type: "Feature", properties: { role: "stop", n: String(i + 1), label: s.label }, geometry: { type: "Point", coordinates: [s.lon, s.lat] } }));
  if (o.place) features.push({ type: "Feature", properties: { role: "place", label: o.place.label }, geometry: { type: "Point", coordinates: [o.place.lon, o.place.lat] } });
  return { type: "FeatureCollection", features };
}

const PALETTE = ["#d1495b", "#2e86ab", "#3c9d5d", "#8e5fb5", "#e08e0b", "#00798c", "#c45ab3", "#6c757d"];

function colorFor(id: string): string {
  let h = 0;
  for (const c of id) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return PALETTE[h % PALETTE.length] ?? "#2e86ab";
}

/** Vector layers for a GeoJSON or vector-tile source of any geometry type. */
function genericVector(l: MapLayer, sourceId: string, geometryType: string, visible: boolean, sourceLayer?: string): { specs: LayerSpecification[]; queryable: string[] } {
  const st = l.style ?? {};
  const vis = visible ? "visible" : "none";
  const p = `u-${l.id}`;
  const op = l.opacity;
  const color = st.color ?? colorFor(l.id);
  const base = { source: sourceId, ...(sourceLayer ? { "source-layer": sourceLayer } : {}), layout: { visibility: vis } } as const;
  const g = geometryType.replace("Multi", "");
  const specs: LayerSpecification[] = [];
  const queryable: string[] = [];
  const isPoly: ExpressionSpecification = ["==", ["geometry-type"], "Polygon"];
  const isLine: ExpressionSpecification = ["==", ["geometry-type"], "LineString"];
  const isPoint: ExpressionSpecification = ["==", ["geometry-type"], "Point"];
  const any = g === "Geometry" || g === "None";
  if (g === "Polygon" || any) {
    specs.push({ id: `${p}-fill`, type: "fill", ...base, filter: isPoly, paint: { "fill-color": ["case", selected, HIGHLIGHT, color], "fill-opacity": ["case", selected, Math.max(0.85, op), 0.55 * op] } });
    specs.push({ id: `${p}-outline`, type: "line", ...base, filter: isPoly, paint: { "line-color": ["case", selected, "#b57a00", st.outlineColor ?? color], "line-width": ["case", selected, 2.5, 1.2], "line-opacity": op } });
    queryable.push(`${p}-fill`);
  }
  if (g === "LineString" || any) {
    const w = st.width ?? 2.5;
    specs.push({ id: `${p}-line`, type: "line", ...base, filter: isLine, layout: { ...base.layout, "line-cap": "round", "line-join": "round" },
      paint: { "line-color": ["case", selected, HIGHLIGHT, color], "line-width": ["case", selected, w + 3, w], "line-opacity": op } });
    queryable.push(`${p}-line`);
  }
  if (g === "Point" || any) {
    const r = st.radius ?? 5;
    specs.push({ id: `${p}-circle`, type: "circle", ...base, filter: isPoint,
      paint: { "circle-color": ["case", selected, HIGHLIGHT, color], "circle-radius": ["case", selected, r + 3, r], "circle-stroke-color": "#ffffff", "circle-stroke-width": 1.5, "circle-opacity": op, "circle-stroke-opacity": op } });
    queryable.push(`${p}-circle`);
  }
  return { specs, queryable };
}

function serviceSource(s: ServiceSource): SourceSpecification | null {
  if (s.kind === "vectortiles") {
    if (s.pmtiles) return { type: "vector", url: `pmtiles://${s.pmtiles}`, attribution: s.attribution };
    return { type: "vector", tiles: s.tiles ?? [], minzoom: s.minzoom, maxzoom: s.maxzoom, attribution: s.attribution };
  }
  if (s.pmtiles) return { type: "raster", url: `pmtiles://${s.pmtiles}`, tileSize: s.tileSize ?? 256, attribution: s.attribution };
  if (!s.tiles?.length) return null;
  return {
    type: "raster",
    tiles: s.tiles,
    tileSize: s.tileSize ?? 256,
    minzoom: s.minzoom,
    maxzoom: s.maxzoom,
    attribution: s.attribution,
    ...(s.bounds ? { bounds: s.bounds as [number, number, number, number] } : {}),
  };
}

/** Editing overlay: the feature being edited, its vertices and the snap target. */
const EDIT_LAYERS: LayerSpecification[] = [
  { id: "edit-fill", type: "fill", source: "edit", filter: ["all", ["==", ["geometry-type"], "Polygon"], ["==", ["get", "role"], "shape"]], paint: { "fill-color": "#ff6b00", "fill-opacity": 0.15 } },
  { id: "edit-line", type: "line", source: "edit", filter: ["==", ["get", "role"], "shape"], paint: { "line-color": "#ff6b00", "line-width": 2.5 } },
  { id: "edit-vertex", type: "circle", source: "edit", filter: ["==", ["get", "role"], "vertex"], paint: { "circle-radius": 6, "circle-color": "#ffffff", "circle-stroke-color": "#ff6b00", "circle-stroke-width": 2.5 } },
  { id: "edit-snap", type: "circle", source: "edit", filter: ["==", ["get", "role"], "snap"], paint: { "circle-radius": 8, "circle-color": "rgba(0,0,0,0)", "circle-stroke-color": "#00a3ff", "circle-stroke-width": 3 } },
];

export interface UserDataContext {
  projectId: string;
  datasets: Record<string, DatasetRecord>;
  /** Phase 5: the 3D scene, when on (terrain tiles URL and building extrusions). */
  view3d?: { enabled: boolean; exaggeration: number; buildings: boolean; terrainUrl: string | null };
}

/** Building heights for 3D: mapped `height`, else `levels` × 3 m (an estimate), else unknown. */
export const BUILDING_HEIGHT: ExpressionSpecification = [
  "case",
  ["has", "height"], ["to-number", ["get", "height"], 0],
  ["has", "levels"], ["*", ["to-number", ["get", "levels"], 0], 3],
  0,
];
export const BUILDING_HEIGHT_COLOR: ExpressionSpecification = ["case", ["has", "height"], "#c9a27e", ["has", "levels"], "#8fa9c4", "#d4d4d4"];
/** Extrusions start at this zoom (level of detail). */
export const BUILDINGS_3D_MINZOOM = 15;

export interface CompiledStyle {
  style: StyleSpecification;
  layers: UserLayerInfo[];
  missingDatasets: string[];
  /** Time-enabled layers with no data in the current frame (shown as gaps, not hidden silently). */
  timeGaps: string[];
}

export function compileStyle(catalog: DataSetCatalog, doc: ProjectDocument, t: Transport, ctx?: UserDataContext): CompiledStyle {
  const layers: LayerSpecification[] = [...basemapLayers(doc.basemap)];
  const infos: UserLayerInfo[] = [];
  const missing: string[] = [];
  const gaps: string[] = [];
  const extra: Record<string, SourceSpecification> = {};
  const frame = currentFrame(doc.time);
  for (const { layer, visible: shown } of drawOrder(doc.layerTree)) {
    let visible = shown;
    const src = layer.source;
    if (src.userDatasetId) {
      const rec = ctx?.datasets[src.userDatasetId];
      if (!rec || !t.data || !ctx) {
        missing.push(layer.name);
        continue;
      }
      // Time slider: whole-dataset times show only in overlapping frames; per-row times filter rows.
      let rowFilter = layer.filter;
      if (frame && rec.time) {
        const tf = timeFilter(frame, rec.time);
        if (tf) rowFilter = layer.filter ? `(${layer.filter}) AND ${tf}` : tf;
        else if (rec.time.start && !overlaps(frame, rec.time.start, rec.time.end)) {
          if (shown) gaps.push(layer.name);
          visible = false;
        }
      }
      if (rec.kind === "raster") {
        const sid = `udr-${layer.id}`;
        const st = layer.style;
        const tiles = t.data.tileUrl(ctx.projectId, rec.id, rec.revision, st ? { bands: st.bands, stretch: st.stretch as Array<[number, number]> | undefined, colormap: st.colormap } : undefined);
        extra[sid] = { type: "raster", tiles: [tiles], tileSize: 256, ...(rec.bbox ? { bounds: rec.bbox } : {}) };
        const id = `u-${layer.id}-raster`;
        layers.push({ id, type: "raster", source: sid, layout: { visibility: visible ? "visible" : "none" }, paint: { "raster-opacity": layer.opacity, "raster-fade-duration": 0 } });
        infos.push({ layerId: layer.id, kind: "user", datasetLogicalId: `user:${rec.id}`, userDatasetId: rec.id, sourceId: sid, styleLayerIds: [id], queryableIds: [] });
      } else {
        const sid = `ud-${rec.id}`;
        extra[sid] = { type: "geojson", data: t.data.geojsonUrl(ctx.projectId, rec.id, rec.revision, rowFilter) };
        const { specs, queryable } = genericVector(layer, sid, rec.geometryType, visible);
        layers.push(...specs);
        infos.push({ layerId: layer.id, kind: "user", datasetLogicalId: `user:${rec.id}`, userDatasetId: rec.id, sourceId: sid, styleLayerIds: specs.map((x) => x.id), queryableIds: queryable });
      }
      continue;
    }
    if (src.service) {
      const sid = `svc-${layer.id}`;
      const spec = serviceSource(src.service);
      if (!spec || t.offline) {
        missing.push(layer.name);
        continue;
      }
      extra[sid] = spec;
      if (src.service.kind === "vectortiles") {
        const { specs } = genericVector(layer, sid, "Geometry", visible, src.service.sourceLayer ?? "default");
        layers.push(...specs);
        infos.push({ layerId: layer.id, kind: "service", datasetLogicalId: `service:${layer.id}`, sourceId: sid, styleLayerIds: specs.map((x) => x.id), queryableIds: [] });
      } else {
        const id = `u-${layer.id}-raster`;
        layers.push({ id, type: "raster", source: sid, layout: { visibility: visible ? "visible" : "none" }, paint: { "raster-opacity": layer.opacity, "raster-fade-duration": 0 } });
        infos.push({ layerId: layer.id, kind: "service", datasetLogicalId: `service:${layer.id}`, sourceId: sid, styleLayerIds: [id], queryableIds: [] });
      }
      continue;
    }
    const d = src.datasetLogicalId ? datasetOf(catalog, src.datasetLogicalId) : undefined;
    if (!d) {
      missing.push(layer.name);
      continue;
    }
    const { specs, info } = userLayers(layer, d, visible);
    layers.push(...specs);
    infos.push(info);
  }
  layers.push(...ROUTE_LAYERS, ...DRAW_LAYERS, ...EDIT_LAYERS);
  const allSources: Record<string, SourceSpecification> = {
    ...sources(catalog, t),
    ...extra,
    draw: { type: "geojson", data: { type: "FeatureCollection", features: [] } },
    route: { type: "geojson", data: { type: "FeatureCollection", features: [] } },
    edit: { type: "geojson", data: { type: "FeatureCollection", features: [] } },
  };
  // A package catalog may lack a source (no tiles in its area): drop the layers that use it
  // instead of letting the renderer reject the whole style.
  const v3 = ctx?.view3d;
  let terrain: StyleSpecification["terrain"] | undefined;
  if (v3?.enabled && v3.terrainUrl) {
    allSources.terrain3d = { type: "raster-dem", tiles: [v3.terrainUrl], tileSize: 256, encoding: "mapbox", maxzoom: 14 };
    terrain = { source: "terrain3d", exaggeration: v3.exaggeration };
    const b = datasetOf(catalog, "osm.buildings")?.tiles;
    if (v3.buildings && b && b.source in allSources) {
      const at = layers.findIndex((l) => l.id === DRAW_LAYERS[0]?.id);
      const ext: LayerSpecification = {
        id: "u3d-buildings",
        type: "fill-extrusion",
        source: b.source,
        "source-layer": b.sourceLayer,
        minzoom: BUILDINGS_3D_MINZOOM,
        paint: { "fill-extrusion-height": BUILDING_HEIGHT, "fill-extrusion-color": BUILDING_HEIGHT_COLOR, "fill-extrusion-opacity": 0.92 },
      };
      layers.splice(at >= 0 ? at : layers.length, 0, ext);
    }
  }
  const usable = layers.filter((l) => !("source" in l) || typeof l.source !== "string" || l.source in allSources);
  return {
    style: {
      version: 8,
      glyphs: t.resourceUrl(catalog.glyphs),
      sprite: t.resourceUrl(catalog.sprite),
      sources: allSources,
      layers: usable,
      ...(terrain ? { terrain } : {}),
    },
    layers: infos,
    missingDatasets: missing,
    timeGaps: gaps,
  };
}
