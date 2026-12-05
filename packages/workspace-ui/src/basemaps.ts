/**
 * Basemaps: the free online providers, what to draw for the project's basemap choice (online,
 * a downloaded offline area, the installed data set, or a basemap the user brought), and the
 * loading of provider styles into layers and sources that the workspace style merges.
 *
 * Online maps are the default. Without a connection (or in automated test sessions, which must
 * not depend on the internet) the downloaded offline area or the installed data set is drawn.
 */
import type { ProjectDocument } from "@solvor/contracts";
import type { LayerSpecification, SourceSpecification, StyleSpecification } from "maplibre-gl";
import { PMTiles } from "pmtiles";
import type { Transport } from "./transport";

export type BasemapKind = "street" | "satellite" | "terrain";
export const BASEMAP_KINDS: BasemapKind[] = ["street", "satellite", "terrain"];
export type BasemapSettings = NonNullable<ProjectDocument["basemaps"]>;
export type CustomBasemap = NonNullable<BasemapSettings["custom"]>[number];
export type OfflineArea = NonNullable<BasemapSettings["offline"]>[number];

/** Limits a provider sets on downloads for offline use (per download). */
export interface OfflineLimits {
  maxTiles: number;
  maxBytes: number;
  parallel: number;
  maxZoom: number;
}

export interface Provider {
  id: string;
  kind: BasemapKind;
  name: string;
  /** Who runs it. */
  by: string;
  description: string;
  attribution: string;
  /** Terms in one sentence, and where to read them. */
  terms: string;
  termsUrl: string;
  /** Street and terrain: a MapLibre style. */
  styleUrl?: string;
  /** Satellite: raster tiles. */
  raster?: { tiles: string[]; maxzoom: number; format: "jpg" | "png" };
  /** Terrain: elevation tiles drawn as hillshade. */
  hillshade?: { tiles: string[]; maxzoom: number; attribution: string };
  /** Satellite: place and road names from this style, drawn over the imagery. */
  labelsFrom?: string;
  /** Downloads for offline use (absent: the provider does not allow them). */
  offline?: OfflineLimits;
  dark?: boolean;
}

const OFM_ATTR = '<a href="https://openfreemap.org" target="_blank">OpenFreeMap</a> © <a href="https://www.openmaptiles.org/" target="_blank">OpenMapTiles</a> Data from <a href="https://www.openstreetmap.org/copyright" target="_blank">OpenStreetMap</a>';
const OFM_TERMS = "Free, including commercial use. Offline downloads up to 3,000 tiles or 50 MB each.";
const OFM_LIMITS: OfflineLimits = { maxTiles: 3000, maxBytes: 50 << 20, parallel: 4, maxZoom: 14 };
const VT_ATTR = '<a href="https://versatiles.org" target="_blank">VersaTiles</a> © <a href="https://www.openstreetmap.org/copyright" target="_blank">OpenStreetMap</a> contributors';
const VT_TERMS = "Free and open; companies are asked to donate part of what they save. No offline downloads.";
const AWS_TERRAIN = {
  tiles: ["https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png"],
  maxzoom: 12,
  attribution: 'Elevation: <a href="https://registry.opendata.aws/terrain-tiles/" target="_blank">Terrain Tiles</a> (Mapzen; SRTM, Copernicus and others)',
};

export const PROVIDERS: Provider[] = [
  { id: "openfreemap-liberty", kind: "street", name: "Liberty", by: "OpenFreeMap", description: "Detailed, colourful street map", attribution: OFM_ATTR, terms: OFM_TERMS, termsUrl: "https://openfreemap.org/tos/", styleUrl: "https://tiles.openfreemap.org/styles/liberty", offline: OFM_LIMITS },
  { id: "openfreemap-bright", kind: "street", name: "Bright", by: "OpenFreeMap", description: "Classic bright street map", attribution: OFM_ATTR, terms: OFM_TERMS, termsUrl: "https://openfreemap.org/tos/", styleUrl: "https://tiles.openfreemap.org/styles/bright", offline: OFM_LIMITS },
  { id: "openfreemap-positron", kind: "street", name: "Positron", by: "OpenFreeMap", description: "Light and quiet, for data on top", attribution: OFM_ATTR, terms: OFM_TERMS, termsUrl: "https://openfreemap.org/tos/", styleUrl: "https://tiles.openfreemap.org/styles/positron", offline: OFM_LIMITS },
  { id: "openfreemap-dark", kind: "street", name: "Dark", by: "OpenFreeMap", description: "Dark, for data on top", attribution: OFM_ATTR, terms: OFM_TERMS, termsUrl: "https://openfreemap.org/tos/", styleUrl: "https://tiles.openfreemap.org/styles/dark", offline: OFM_LIMITS, dark: true },
  { id: "openfreemap-fiord", kind: "street", name: "Fiord", by: "OpenFreeMap", description: "Dark blue", attribution: OFM_ATTR, terms: OFM_TERMS, termsUrl: "https://openfreemap.org/tos/", styleUrl: "https://tiles.openfreemap.org/styles/fiord", offline: OFM_LIMITS, dark: true },
  { id: "versatiles-colorful", kind: "street", name: "Colorful", by: "VersaTiles", description: "Colourful street map from a second provider", attribution: VT_ATTR, terms: VT_TERMS, termsUrl: "https://versatiles.org", styleUrl: "https://tiles.versatiles.org/assets/styles/colorful/style.json" },
  { id: "versatiles-gray", kind: "street", name: "Gray", by: "VersaTiles", description: "Grey street map from a second provider", attribution: VT_ATTR, terms: VT_TERMS, termsUrl: "https://versatiles.org", styleUrl: "https://tiles.versatiles.org/assets/styles/gray/style.json" },
  {
    id: "eox-s2cloudless-2016",
    kind: "satellite",
    name: "Sentinel-2 cloudless 2016",
    by: "EOX",
    description: "Cloud-free satellite mosaic of the world (10 m), with place and road names",
    attribution: '<a href="https://s2maps.eu" target="_blank">Sentinel-2 cloudless 2016</a> by EOX IT Services GmbH (contains modified Copernicus Sentinel data 2016), CC BY 4.0',
    terms: "CC BY 4.0: free, including commercial use, with attribution.",
    termsUrl: "https://s2maps.eu",
    raster: { tiles: ["https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless_3857/default/g/{z}/{y}/{x}.jpg"], maxzoom: 14, format: "jpg" },
    labelsFrom: "https://tiles.openfreemap.org/styles/liberty",
    offline: { maxTiles: 3000, maxBytes: 50 << 20, parallel: 4, maxZoom: 14 },
  },
  { id: "openfreemap-positron-hillshade", kind: "terrain", name: "Hillshade, light", by: "OpenFreeMap + Terrain Tiles", description: "Relief shading under a light street map", attribution: OFM_ATTR, terms: OFM_TERMS, termsUrl: "https://openfreemap.org/tos/", styleUrl: "https://tiles.openfreemap.org/styles/positron", hillshade: AWS_TERRAIN, offline: OFM_LIMITS },
  { id: "openfreemap-liberty-hillshade", kind: "terrain", name: "Hillshade, colourful", by: "OpenFreeMap + Terrain Tiles", description: "Relief shading under the detailed street map", attribution: OFM_ATTR, terms: OFM_TERMS, termsUrl: "https://openfreemap.org/tos/", styleUrl: "https://tiles.openfreemap.org/styles/liberty", hillshade: AWS_TERRAIN, offline: OFM_LIMITS },
];

export const DEFAULT_PROVIDER: Record<BasemapKind, string> = {
  street: "openfreemap-liberty",
  satellite: "eox-s2cloudless-2016",
  terrain: "openfreemap-positron-hillshade",
};

export const KIND_LABEL: Record<BasemapKind, string> = { street: "Street", satellite: "Satellite", terrain: "Terrain" };

export function providerById(id: string | undefined): Provider | undefined {
  return PROVIDERS.find((p) => p.id === id);
}

export function choiceFor(doc: ProjectDocument, kind: BasemapKind): { provider: Provider; source: "auto" | "device" } {
  const c = doc.basemaps?.[kind];
  const provider = providerById(c?.provider) ?? (providerById(DEFAULT_PROVIDER[kind]) as Provider);
  return { provider: provider.kind === kind ? provider : (providerById(DEFAULT_PROVIDER[kind]) as Provider), source: c?.source ?? "auto" };
}

export function isBuiltInKind(b: string): b is BasemapKind {
  return b === "street" || b === "satellite" || b === "terrain";
}

// ------------------------------------------------------------------ what to draw

export type BasemapPlan =
  | { mode: "none" }
  | { mode: "installed"; kind: BasemapKind; reason: "offline" | "device" | "automated" }
  | { mode: "online"; kind: BasemapKind; provider: Provider }
  | { mode: "offline-area"; kind: BasemapKind; provider: Provider | undefined; area: OfflineArea }
  | { mode: "custom"; basemap: CustomBasemap }
  | { mode: "missing"; name: string };

let testSession = false;

/** The host marks automated test sessions it starts (desktop: SOLVOR_TEST_SESSION). */
export function setTestSession(on: boolean): void {
  testSession = on;
}

/** Online basemaps are used unless the host is offline or this is an automated test session
 * (a WebDriver browser, or a session the host marked). */
export function automatedSession(): boolean {
  return testSession || (typeof navigator !== "undefined" && navigator.webdriver === true);
}

export function basemapPlan(doc: ProjectDocument, env: { online: boolean; automated?: boolean }): BasemapPlan {
  const b = doc.basemap;
  if (b === "none") return { mode: "none" };
  if (b.startsWith("custom:")) {
    const id = b.slice(7);
    const c = doc.basemaps?.custom?.find((x) => x.id === id);
    if (!c) return { mode: "missing", name: id };
    if ((c.type === "style" || c.type === "xyz" || c.type === "pmtiles") && !env.online) return { mode: "missing", name: c.name };
    return { mode: "custom", basemap: c };
  }
  const kind: BasemapKind = isBuiltInKind(b) ? b : "street";
  const { provider, source } = choiceFor(doc, kind);
  const areas = (doc.basemaps?.offline ?? []).filter((a) => a.kind === kind);
  const area = areas.find((a) => a.provider === provider.id) ?? areas[0];
  if (source === "device") return area ? { mode: "offline-area", kind, provider: providerById(area.provider), area } : { mode: "installed", kind, reason: "device" };
  if (env.automated) return { mode: "installed", kind, reason: "automated" };
  if (env.online) return { mode: "online", kind, provider };
  return area ? { mode: "offline-area", kind, provider: providerById(area.provider), area } : { mode: "installed", kind, reason: "offline" };
}

/** A short sentence for the gallery: what is drawn and from where. */
export function planLabel(plan: BasemapPlan): string {
  switch (plan.mode) {
    case "none":
      return "No basemap";
    case "online":
      return `${plan.provider.by} ${plan.provider.name}, online`;
    case "offline-area":
      return `Offline copy: ${plan.area.name}`;
    case "installed":
      return plan.reason === "offline" ? "No connection: the map stored on this device" : plan.reason === "device" ? "The map stored on this device" : "The map stored on this device (test session)";
    case "custom":
      return `${plan.basemap.name} (your basemap)`;
    case "missing":
      return `${plan.name} is not available here`;
  }
}

export function planKey(plan: BasemapPlan): string {
  switch (plan.mode) {
    case "online":
      return `online:${plan.provider.id}`;
    case "offline-area":
      return `area:${plan.area.fileId}`;
    case "custom":
      return `custom:${JSON.stringify(plan.basemap)}`;
    default:
      return plan.mode;
  }
}

// ------------------------------------------------------------------ loading styles

/** A loaded basemap: layers and sources (ids prefixed `ob-`), its glyphs and sprite. */
export interface BaseStyle {
  key: string;
  layers: LayerSpecification[];
  sources: Record<string, SourceSpecification>;
  glyphs?: string;
  sprite?: StyleSpecification["sprite"];
  attribution: string;
}

export interface BaseEnv {
  transport: Transport;
  projectId: string;
  /** Project datasets (an imported image used as a basemap draws from its tiles). */
  datasets?: Record<string, { revision: number }>;
}

const PREFIX = "ob-";
const styleCache = new Map<string, Promise<StyleSpecification>>();

async function fetchStyle(url: string): Promise<StyleSpecification> {
  let p = styleCache.get(url);
  if (!p) {
    p = fetch(url).then(async (r) => {
      if (!r.ok) throw new Error(`the map style could not be loaded (HTTP ${r.status})`);
      return (await r.json()) as StyleSpecification;
    });
    styleCache.set(url, p);
    p.catch(() => styleCache.delete(url));
  }
  return p;
}

const abs = (u: string, base: string) => {
  try {
    return new URL(u, base).toString().replace(/%7B/g, "{").replace(/%7D/g, "}");
  } catch {
    return u;
  }
};

/** Prefix a style's sources and layers so they cannot clash with the project's own. */
export function prefixStyle(style: StyleSpecification, baseUrl: string, attribution: string, prefix = PREFIX): Pick<BaseStyle, "layers" | "sources" | "glyphs" | "sprite"> {
  const sources: Record<string, SourceSpecification> = {};
  for (const [id, src] of Object.entries(style.sources ?? {})) {
    const s = { ...(src as unknown as Record<string, unknown>) };
    if (typeof s.url === "string" && !s.url.startsWith("pmtiles://")) s.url = abs(s.url, baseUrl);
    if (Array.isArray(s.tiles)) s.tiles = (s.tiles as string[]).map((t) => abs(t, baseUrl));
    s.attribution = attribution;
    sources[prefix + id] = s as unknown as SourceSpecification;
  }
  const layers: LayerSpecification[] = [];
  for (const l of style.layers ?? []) {
    const src = (l as { source?: unknown }).source;
    if (typeof src === "string" && !(prefix + src in sources)) continue;
    layers.push({ ...l, id: prefix + l.id, ...(typeof src === "string" ? { source: prefix + src } : {}) } as LayerSpecification);
  }
  const sprite = typeof style.sprite === "string" ? abs(style.sprite, baseUrl) : Array.isArray(style.sprite) ? style.sprite.map((s) => ({ ...s, url: abs(s.url, baseUrl) })) : undefined;
  return { sources, layers, glyphs: style.glyphs ? abs(style.glyphs, baseUrl) : undefined, sprite };
}

/** Insert hillshade from elevation tiles under roads, water names and labels. */
export function withHillshade(b: Pick<BaseStyle, "layers" | "sources">, dem: SourceSpecification): void {
  b.sources[`${PREFIX}dem`] = dem;
  const hill: LayerSpecification = {
    id: `${PREFIX}hillshade`,
    type: "hillshade",
    source: `${PREFIX}dem`,
    paint: { "hillshade-exaggeration": 0.3, "hillshade-shadow-color": "rgba(52, 58, 64, 0.38)", "hillshade-highlight-color": "rgba(255, 255, 255, 0.18)", "hillshade-accent-color": "rgba(52, 58, 64, 0.2)" },
  } as LayerSpecification;
  const at = b.layers.findIndex((l) => {
    const sl = (l as { "source-layer"?: string })["source-layer"];
    return l.type === "symbol" || sl === "water" || sl === "transportation" || sl === "building";
  });
  b.layers.splice(at < 0 ? b.layers.length : at, 0, hill);
}

/** Name labels of a street style, recoloured to read over imagery (no icons). */
export function imageryLabels(style: StyleSpecification, baseUrl: string, attribution: string): Pick<BaseStyle, "layers" | "sources" | "glyphs"> {
  const p = prefixStyle(style, baseUrl, attribution, `${PREFIX}lbl-`);
  const keep = new Set(["place", "water_name", "transportation_name"]);
  const layers = p.layers
    .filter((l) => l.type === "symbol" && keep.has((l as { "source-layer"?: string })["source-layer"] ?? "") && !l.id.includes("shield"))
    .map((l) => {
      const layout = { ...((l as { layout?: Record<string, unknown> }).layout ?? {}) };
      delete layout["icon-image"];
      return { ...l, layout, paint: { "text-color": "#ffffff", "text-halo-color": "rgba(0, 0, 0, 0.8)", "text-halo-width": 1.4 } } as LayerSpecification;
    });
  const used = new Set(layers.map((l) => (l as { source: string }).source));
  return { layers, sources: Object.fromEntries(Object.entries(p.sources).filter(([k]) => used.has(k))), glyphs: p.glyphs };
}

const rasterLayer = (id: string, source: string): LayerSpecification => ({ id, type: "raster", source, paint: { "raster-fade-duration": 0 } }) as LayerSpecification;

/** A neutral style for vector tiles of an unknown layout: every layer as fills, lines, points and names. */
export function genericVectorStyle(source: string, layerIds: string[]): LayerSpecification[] {
  const out: LayerSpecification[] = [{ id: `${PREFIX}bg`, type: "background", paint: { "background-color": "#f2efe9" } } as LayerSpecification];
  for (const id of layerIds) {
    const base = { source, "source-layer": id };
    out.push(
      { id: `${PREFIX}${id}-fill`, type: "fill", ...base, filter: ["==", ["geometry-type"], "Polygon"], paint: { "fill-color": "#d9d4ca", "fill-opacity": 0.6, "fill-outline-color": "#b9b2a6" } } as LayerSpecification,
      { id: `${PREFIX}${id}-line`, type: "line", ...base, filter: ["==", ["geometry-type"], "LineString"], paint: { "line-color": "#9a9286", "line-width": 1 } } as LayerSpecification,
      { id: `${PREFIX}${id}-point`, type: "circle", ...base, filter: ["==", ["geometry-type"], "Point"], paint: { "circle-radius": 3, "circle-color": "#6f675c" } } as LayerSpecification,
      { id: `${PREFIX}${id}-label`, type: "symbol", ...base, layout: { "text-field": ["coalesce", ["get", "name:en"], ["get", "name"]], "text-font": ["Noto Sans Regular"], "text-size": 11 }, paint: { "text-color": "#333", "text-halo-color": "#fff", "text-halo-width": 1.2 } } as LayerSpecification,
    );
  }
  return out;
}

async function vectorLayerIds(url: string): Promise<string[]> {
  try {
    const meta = (await new PMTiles(url).getMetadata()) as { vector_layers?: Array<{ id: string }> };
    return (meta.vector_layers ?? []).map((l) => l.id);
  } catch {
    return [];
  }
}

/** Load what a plan draws. Online styles are cached per URL; the result is stable per plan. */
export async function loadBaseStyle(plan: BasemapPlan, env: BaseEnv): Promise<BaseStyle | null> {
  const key = planKey(plan);
  if (plan.mode === "online") {
    const p = plan.provider;
    if (p.raster) {
      const out: BaseStyle = { key, attribution: p.attribution, layers: [rasterLayer(`${PREFIX}imagery`, `${PREFIX}imagery`)], sources: { [`${PREFIX}imagery`]: { type: "raster", tiles: p.raster.tiles, tileSize: 256, maxzoom: p.raster.maxzoom, attribution: p.attribution } } };
      if (p.labelsFrom) {
        try {
          const lbl = imageryLabels(await fetchStyle(p.labelsFrom), p.labelsFrom, OFM_ATTR);
          out.layers.push(...lbl.layers);
          Object.assign(out.sources, lbl.sources);
          out.glyphs = lbl.glyphs;
        } catch {
          // Imagery without names is still a useful basemap.
        }
      }
      return out;
    }
    const style = await fetchStyle(p.styleUrl as string);
    const b = prefixStyle(style, p.styleUrl as string, p.attribution);
    if (p.hillshade) withHillshade(b, { type: "raster-dem", tiles: p.hillshade.tiles, tileSize: 256, maxzoom: p.hillshade.maxzoom, encoding: "terrarium", attribution: p.hillshade.attribution });
    return { key, attribution: p.attribution, ...b };
  }
  const files = env.transport.data?.basemaps;
  if (plan.mode === "offline-area") {
    if (!files) return null;
    const base = files.fileUrl(env.projectId, plan.area.fileId, "");
    const attribution = plan.provider?.attribution ?? "";
    if (plan.kind === "satellite") {
      return { key, attribution, layers: [rasterLayer(`${PREFIX}imagery`, `${PREFIX}imagery`)], sources: { [`${PREFIX}imagery`]: { type: "raster", url: `pmtiles://${base}tiles.pmtiles`, tileSize: 256, attribution } } };
    }
    const style = await localStyle(base);
    const b = prefixStyle(style, base, attribution);
    if (plan.kind === "terrain") withHillshade(b, { type: "raster-dem", url: `pmtiles://${base}dem.pmtiles`, tileSize: 256, encoding: "terrarium", attribution: plan.provider?.hillshade?.attribution ?? "" });
    return { key, attribution, ...b };
  }
  if (plan.mode === "custom") {
    const c = plan.basemap;
    const attribution = c.attribution;
    if (c.type === "style" && c.url) {
      const b = prefixStyle(await fetchStyle(c.url), c.url, attribution);
      return { key, attribution, ...b };
    }
    if (c.type === "xyz" && c.url) {
      return { key, attribution, layers: [rasterLayer(`${PREFIX}custom`, `${PREFIX}custom`)], sources: { [`${PREFIX}custom`]: { type: "raster", tiles: [c.url], tileSize: 256, minzoom: c.minzoom ?? 0, maxzoom: c.maxzoom ?? 19, attribution, ...(c.bounds ? { bounds: c.bounds as [number, number, number, number] } : {}) } } };
    }
    if (c.type === "dataset" && c.datasetId && env.transport.data) {
      const tiles = env.transport.data.tileUrl(env.projectId, c.datasetId, env.datasets?.[c.datasetId]?.revision ?? 0);
      return { key, attribution, layers: [rasterLayer(`${PREFIX}custom`, `${PREFIX}custom`)], sources: { [`${PREFIX}custom`]: { type: "raster", tiles: [tiles], tileSize: 256, attribution, ...(c.bounds ? { bounds: c.bounds as [number, number, number, number] } : {}) } } };
    }
    const archive = c.type === "pmtiles" ? c.url : c.type === "file" && c.fileId && files ? `${files.fileUrl(env.projectId, c.fileId, "")}tiles.pmtiles` : undefined;
    if (!archive) return null;
    const src = `${PREFIX}custom`;
    if (c.tileType === "raster") {
      return { key, attribution, layers: [rasterLayer(src, src)], sources: { [src]: { type: "raster", url: `pmtiles://${archive}`, tileSize: 256, attribution } } };
    }
    // Vector tiles: a saved style (files from OpenMapTiles-layout downloads), the Protomaps
    // style for Protomaps-layout files, or a neutral style for anything else.
    if (c.type === "file" && c.fileId && files && c.schema === "openmaptiles") {
      try {
        const base = files.fileUrl(env.projectId, c.fileId, "");
        const b = prefixStyle(await localStyle(base), base, attribution);
        return { key, attribution, ...b };
      } catch {
        // No saved style: fall through to the neutral one.
      }
    }
    const sources: Record<string, SourceSpecification> = { [src]: { type: "vector", url: `pmtiles://${archive}`, attribution } };
    if (c.schema === "protomaps") {
      const { layers: protomapsLayers, namedFlavor } = await import("@protomaps/basemaps");
      const layers = protomapsLayers(src, namedFlavor("light"), { lang: "en" }).map((l) => ({ ...l, id: `${PREFIX}${l.id}` }) as LayerSpecification);
      return { key, attribution, layers, sources, glyphs: "https://protomaps.github.io/basemaps-assets/fonts/{fontstack}/{range}.pbf", sprite: "https://protomaps.github.io/basemaps-assets/sprites/v4/light" };
    }
    return { key, attribution, layers: genericVectorStyle(src, await vectorLayerIds(archive)), sources };
  }
  return null;
}

async function localStyle(base: string): Promise<StyleSpecification> {
  const r = await fetch(`${base}style.json`);
  if (!r.ok) throw new Error("the offline map style is missing");
  return JSON.parse((await r.text()).replaceAll("{base}", base.replace(/\/$/, ""))) as StyleSpecification;
}

// ------------------------------------------------------------------ offline download planning

/** Tiles needed for a box at zooms min..max (Web Mercator, XYZ). */
export function tileCount(bbox: [number, number, number, number], minz: number, maxz: number): number {
  let n = 0;
  for (let z = minz; z <= maxz; z++) {
    const [x0, y0, x1, y1] = tileRange(bbox, z);
    n += (x1 - x0 + 1) * (y1 - y0 + 1);
  }
  return n;
}

export function tileRange(b: [number, number, number, number], z: number): [number, number, number, number] {
  const n = 2 ** z;
  const tx = (lon: number) => Math.min(n - 1, Math.max(0, Math.floor(((lon + 180) / 360) * n)));
  const ty = (lat: number) => {
    const r = (Math.max(-85.0511, Math.min(85.0511, lat)) * Math.PI) / 180;
    return Math.min(n - 1, Math.max(0, Math.floor(((1 - Math.log(Math.tan(r) + 1 / Math.cos(r)) / Math.PI) / 2) * n)));
  };
  return [tx(b[0]), ty(b[3]), tx(b[2]), ty(b[1])];
}

/** Rough size: vector street tiles ~25 KB, imagery ~15 KB, elevation ~60 KB (z ≤ 12). */
export function estimateDownload(kind: BasemapKind, bbox: [number, number, number, number], minz: number, maxz: number): { tiles: number; bytes: number } {
  const main = tileCount(bbox, minz, maxz);
  const per = kind === "satellite" ? 15_000 : 25_000;
  const dem = kind === "terrain" ? tileCount(bbox, minz, Math.min(maxz, 12)) : 0;
  return { tiles: main + dem, bytes: main * per + dem * 60_000 };
}

/**
 * What an offline package should download of the project's on-screen basemap for its area: the
 * same request as an offline area, with the most detail the provider's limits allow (and not
 * more than the package's own detail). Null when the basemap cannot be downloaded (a custom
 * basemap, "None", or a provider without offline downloads).
 */
export function packageBasemap(
  doc: ProjectDocument,
  bbox: [number, number, number, number],
  maxZoom: number,
  name: string,
): { request: NonNullable<import("./data").PackageRequest["basemap"]>; estimate: { tiles: number; bytes: number }; provider: Provider } | null {
  if (!isBuiltInKind(doc.basemap)) return null;
  const kind = doc.basemap;
  const provider = choiceFor(doc, kind).provider;
  const limits = provider.offline;
  if (!limits) return null;
  const z = Math.min(maxZoom, bestMaxZoom(kind, bbox, limits));
  return {
    provider,
    estimate: estimateDownload(kind, bbox, 0, z),
    request: {
      kind,
      provider: provider.id,
      name: `${KIND_LABEL[kind]} basemap, ${name}`.slice(0, 100),
      maxzoom: z,
      styleUrl: provider.styleUrl,
      tiles: provider.raster?.tiles,
      dem: provider.hillshade ? { tiles: provider.hillshade.tiles, maxzoom: Math.min(z, provider.hillshade.maxzoom) } : undefined,
      limits: { maxTiles: limits.maxTiles, maxBytes: limits.maxBytes, parallel: limits.parallel },
    },
  };
}

/** The highest zoom whose download for the box stays within the provider's limits. */
export function bestMaxZoom(kind: BasemapKind, bbox: [number, number, number, number], limits: OfflineLimits): number {
  let z = 0;
  for (let cand = 0; cand <= limits.maxZoom; cand++) {
    const e = estimateDownload(kind, bbox, 0, cand);
    if (e.tiles > limits.maxTiles || e.bytes > limits.maxBytes) break;
    z = cand;
  }
  return z;
}
