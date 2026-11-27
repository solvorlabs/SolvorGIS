/**
 * Free online services that make the app useful outside the installed region:
 *
 * - place search and reverse lookup: Photon (komoot), OpenStreetMap data, fair use;
 * - elevation: AWS Terrain Tiles (Terrarium PNG), open data;
 * - OpenStreetMap features for an area: the Overpass API, fair use, with a second server.
 *
 * They are used only with a connection, never in automated test sessions, and each answer is
 * labelled with where it came from. Queries (search text, map positions, areas) go to these
 * services; About and the guides say so.
 */
import { automatedSession } from "./basemaps";
import { lineLength, type LngLat } from "./geo";
import type { Profile } from "./data";

export interface OnlineEnv {
  network: boolean;
  transport: { offline: boolean };
}

/** Online services may be used: a connection, not forced offline, not an automated session. */
export function onlineAllowed(s: OnlineEnv): boolean {
  return s.network && !s.transport.offline && !automatedSession();
}

/** True when the point lies outside the installed region (with a small margin). */
export function outsideRegion(p: LngLat, bbox: number[]): boolean {
  const [w, s, e, n] = bbox as [number, number, number, number];
  const m = 0.02;
  return p[0] < w - m || p[0] > e + m || p[1] < s - m || p[1] > n + m;
}

// ------------------------------------------------------------------ places (Photon)

const PHOTON = "https://photon.komoot.io";

export interface OnlinePlace {
  id: string;
  name: string;
  /** "Connaught Place, New Delhi, India" */
  label: string;
  category: string;
  lon: number;
  lat: number;
  /** [west, south, east, north] when the place is an area. */
  bbox: [number, number, number, number] | null;
}

interface PhotonFeature {
  properties: Record<string, unknown> & { extent?: [number, number, number, number] };
  geometry: { coordinates: [number, number] };
}

const words = (v: unknown) => (typeof v === "string" && v.trim() ? v.trim() : null);

function placeOf(f: PhotonFeature): OnlinePlace {
  const p = f.properties;
  const name = words(p.name) ?? [words(p.street), words(p.housenumber)].filter(Boolean).join(" ") ?? "Place";
  const context = [words(p.city) ?? words(p.county), words(p.state), words(p.country)].filter((x) => x && x !== name);
  const value = (words(p.osm_value) ?? words(p.type) ?? "place").replace(/_/g, " ");
  const e = p.extent;
  return {
    id: `${p.osm_type ?? ""}${p.osm_id ?? Math.random()}`,
    name: name || "Place",
    label: [name, ...new Set(context)].filter(Boolean).join(", "),
    category: value.charAt(0).toUpperCase() + value.slice(1),
    lon: f.geometry.coordinates[0],
    lat: f.geometry.coordinates[1],
    // Photon extents are [west, north, east, south].
    bbox: e ? [e[0], e[3], e[2], e[1]] : null,
  };
}

/** Search places anywhere; results near `near` rank higher. */
export async function searchPlaces(q: string, near?: LngLat, limit = 6, signal?: AbortSignal): Promise<OnlinePlace[]> {
  const u = new URL(`${PHOTON}/api/`);
  u.searchParams.set("q", q);
  u.searchParams.set("limit", String(limit));
  u.searchParams.set("lang", "en");
  if (near) {
    u.searchParams.set("lon", near[0].toFixed(4));
    u.searchParams.set("lat", near[1].toFixed(4));
  }
  const r = await fetch(u, { signal });
  if (!r.ok) throw new Error(`place search answered HTTP ${r.status}`);
  const j = (await r.json()) as { features?: PhotonFeature[] };
  return (j.features ?? []).map(placeOf);
}

/** The nearest named place or address to a point, with its distance. */
export async function reversePlace(p: LngLat, signal?: AbortSignal): Promise<(OnlinePlace & { distanceM: number }) | null> {
  const u = new URL(`${PHOTON}/reverse`);
  u.searchParams.set("lon", p[0].toFixed(6));
  u.searchParams.set("lat", p[1].toFixed(6));
  u.searchParams.set("lang", "en");
  u.searchParams.set("limit", "5");
  u.searchParams.set("radius", "1");
  const r = await fetch(u, { signal });
  if (!r.ok) throw new Error(`place lookup answered HTTP ${r.status}`);
  const all = (((await r.json()) as { features?: PhotonFeature[] }).features ?? []).map(placeOf).map((x) => ({ ...x, distanceM: metresBetween(p, [x.lon, x.lat]) }));
  // The nearest place that has a name of its own, else the nearest address.
  return [...all].sort((a, b) => a.distanceM - b.distanceM)[0] ?? null;
}

/** Great-circle distance in metres. */
export function metresBetween(a: LngLat, b: LngLat): number {
  const rad = Math.PI / 180;
  const dLat = (b[1] - a[1]) * rad;
  const dLon = (b[0] - a[0]) * rad;
  const h = Math.sin(dLat / 2) ** 2 + Math.cos(a[1] * rad) * Math.cos(b[1] * rad) * Math.sin(dLon / 2) ** 2;
  return 2 * 6371008.8 * Math.asin(Math.min(1, Math.sqrt(h)));
}

export interface NearbyPlace {
  name: string;
  kind: string;
  lon: number;
  lat: number;
  distanceM: number;
}

const humanize = (v: string) => v.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());

/** Overpass query for named shops, amenities, sights and stops around a point. */
export function nearbyQuery(p: LngLat, radiusM: number): string {
  const around = `(around:${Math.round(radiusM)},${p[1].toFixed(6)},${p[0].toFixed(6)})`;
  const sel = ['["name"]["amenity"]', '["name"]["shop"]', '["name"]["tourism"]', '["name"]["leisure"]', '["name"]["railway"="station"]', '["name"]["highway"="bus_stop"]'];
  return `[out:json][timeout:25];(${sel.map((s) => `nwr${s}${around}`).join(";")};);out center 200;`;
}

const POI_KEYS = ["amenity", "shop", "tourism", "leisure", "historic", "office", "craft"];

/** Places of interest from Photon results (streets, buildings and boundaries left out). */
export function photonNearby(features: Array<{ properties: Record<string, unknown>; geometry: { coordinates: [number, number] } }>, p: LngLat): NearbyPlace[] {
  const out: NearbyPlace[] = [];
  for (const f of features) {
    const pr = f.properties;
    const key = String(pr.osm_key ?? "");
    const value = String(pr.osm_value ?? "");
    const stop = (key === "railway" && value === "station") || (key === "highway" && value === "bus_stop") || (key === "public_transport" && value === "station");
    if (!pr.name || !(POI_KEYS.includes(key) || stop)) continue;
    const [lon, lat] = f.geometry.coordinates;
    out.push({ name: String(pr.name), kind: humanize(stop ? (value === "bus_stop" ? "bus stop" : "station") : value), lon, lat, distanceM: metresBetween(p, [lon, lat]) });
  }
  return out.sort((a, b) => a.distanceM - b.distanceM);
}

/**
 * Named places of interest near a point, nearest first: Photon's reverse lookup (fast), else
 * OpenStreetMap through Overpass (slower when the public servers are busy).
 */
export async function nearbyPlaces(p: LngLat, radiusM = 500, limit = 6, signal?: AbortSignal): Promise<NearbyPlace[]> {
  try {
    const u = new URL(`${PHOTON}/reverse`);
    u.searchParams.set("lon", p[0].toFixed(6));
    u.searchParams.set("lat", p[1].toFixed(6));
    u.searchParams.set("lang", "en");
    u.searchParams.set("limit", "30");
    u.searchParams.set("radius", String(radiusM / 1000));
    const r = await fetch(u, { signal });
    if (r.ok) {
      const found = photonNearby(((await r.json()) as { features?: PhotonFeature[] }).features ?? [], p).filter((n) => n.distanceM <= radiusM);
      if (found.length) return found.slice(0, limit);
    }
  } catch (e) {
    if (signal?.aborted) throw e;
  }
  const els = (await fetchOsm(nearbyQuery(p, radiusM), undefined, signal)) as Array<OsmElement & { center?: { lat: number; lon: number } }>;
  const out: NearbyPlace[] = [];
  for (const e of els) {
    const lat = e.lat ?? e.center?.lat;
    const lon = e.lon ?? e.center?.lon;
    const t = e.tags ?? {};
    if (lat === undefined || lon === undefined || !t.name) continue;
    const kind = t.amenity ?? t.shop ?? t.tourism ?? t.leisure ?? (t.railway === "station" ? "station" : t.highway === "bus_stop" ? "bus stop" : "place");
    out.push({ name: t.name, kind: humanize(kind), lon, lat, distanceM: metresBetween(p, [lon, lat]) });
  }
  return out.sort((a, b) => a.distanceM - b.distanceM).slice(0, limit);
}

/** Zoom that shows a box in a viewport of about this size (Web Mercator, 512 px tiles). */
export function zoomForBox(b: [number, number, number, number], px = 900): number {
  const dx = Math.max(1e-6, b[2] - b[0]);
  const z = Math.log2((360 / dx) * (px / 512));
  return Math.max(2, Math.min(17, z));
}

// ------------------------------------------------------------------ elevation (Terrain Tiles)

export const TERRARIUM = "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png";
export const ONLINE_ELEVATION_LABEL = "Terrain Tiles (online; SRTM, Copernicus and others)";
/** Elevation source id of the online Terrain Tiles (profiles and 3D). */
export const ONLINE_TERRAIN_ID = "online-terrain-tiles";
const TILE_Z = 13;
const tiles = new Map<string, Promise<ImageData | null>>();

async function tilePixels(z: number, x: number, y: number): Promise<ImageData | null> {
  const key = `${z}/${x}/${y}`;
  let p = tiles.get(key);
  if (!p) {
    p = (async () => {
      const r = await fetch(TERRARIUM.replace("{z}", String(z)).replace("{x}", String(x)).replace("{y}", String(y)));
      if (!r.ok) return null;
      const bmp = await createImageBitmap(await r.blob());
      const c = typeof OffscreenCanvas !== "undefined" ? new OffscreenCanvas(bmp.width, bmp.height) : Object.assign(document.createElement("canvas"), { width: bmp.width, height: bmp.height });
      const ctx = c.getContext("2d") as CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D | null;
      if (!ctx) return null;
      ctx.drawImage(bmp, 0, 0);
      return ctx.getImageData(0, 0, bmp.width, bmp.height);
    })();
    tiles.set(key, p);
    p.catch(() => tiles.delete(key));
    if (tiles.size > 200) tiles.delete(tiles.keys().next().value as string);
  }
  return p;
}

/** Terrarium encoding: (R × 256 + G + B / 256) − 32768 metres. */
export function terrariumHeight(r: number, g: number, b: number): number {
  return r * 256 + g + b / 256 - 32768;
}

/** Elevations (metres) at points from the online Terrain Tiles, bilinear between cells. */
export async function onlineElevations(points: LngLat[]): Promise<Array<number | null>> {
  const n = 2 ** TILE_Z;
  return Promise.all(
    points.map(async ([lon, lat]) => {
      const fx = ((lon + 180) / 360) * n;
      const r = (Math.max(-85.05, Math.min(85.05, lat)) * Math.PI) / 180;
      const fy = ((1 - Math.log(Math.tan(r) + 1 / Math.cos(r)) / Math.PI) / 2) * n;
      const tx = Math.floor(fx);
      const ty = Math.floor(fy);
      const img = await tilePixels(TILE_Z, tx, ty).catch(() => null);
      if (!img) return null;
      const px = Math.min(img.width - 1.001, Math.max(0, (fx - tx) * img.width - 0.5));
      const py = Math.min(img.height - 1.001, Math.max(0, (fy - ty) * img.height - 0.5));
      const x0 = Math.floor(px);
      const y0 = Math.floor(py);
      const at = (x: number, y: number) => {
        const i = (y * img.width + x) * 4;
        return terrariumHeight(img.data[i] as number, img.data[i + 1] as number, img.data[i + 2] as number);
      };
      const dx = px - x0;
      const dy = py - y0;
      const v = at(x0, y0) * (1 - dx) * (1 - dy) + at(x0 + 1, y0) * dx * (1 - dy) + at(x0, y0 + 1) * (1 - dx) * dy + at(x0 + 1, y0 + 1) * dx * dy;
      return Math.round(v * 10) / 10;
    }),
  );
}

/** Points every `intervalM` metres along a line (geodesic lengths), with their distance. */
export function samplePoints(line: LngLat[], intervalM: number, max = 1000): Array<{ distanceM: number; p: LngLat }> {
  const total = lineLength(line);
  const step = Math.max(intervalM, total / max);
  const out: Array<{ distanceM: number; p: LngLat }> = [];
  let acc = 0;
  out.push({ distanceM: 0, p: line[0] as LngLat });
  let next = step;
  for (let i = 1; i < line.length; i++) {
    const a = line[i - 1] as LngLat;
    const b = line[i] as LngLat;
    const seg = lineLength([a, b]);
    while (next <= acc + seg && seg > 0) {
      const t = (next - acc) / seg;
      out.push({ distanceM: next, p: [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t] });
      next += step;
    }
    acc += seg;
  }
  if (total - (out.at(-1)?.distanceM ?? 0) > 0.01) out.push({ distanceM: total, p: line.at(-1) as LngLat });
  return out;
}

/** An elevation profile from the online Terrain Tiles (same shape as a host profile). */
export async function onlineProfile(line: LngLat[], intervalM: number): Promise<Profile> {
  const pts = samplePoints(line, Math.max(1, intervalM));
  const z = await onlineElevations(pts.map((x) => x.p));
  let gain = 0;
  let loss = 0;
  let prev: number | null = null;
  for (const v of z) {
    if (v === null) continue;
    if (prev !== null) {
      if (v > prev) gain += v - prev;
      else loss += prev - v;
    }
    prev = v;
  }
  const known = z.filter((v): v is number => v !== null);
  return {
    source: ONLINE_ELEVATION_LABEL,
    verticalUnits: "m",
    verticalDatum: "EGM96 (approximately mean sea level)",
    intervalM: pts.length > 1 ? (pts[1]?.distanceM ?? intervalM) : intervalM,
    interpolation: "bilinear",
    lengthM: pts.at(-1)?.distanceM ?? 0,
    minM: known.length ? Math.min(...known) : null,
    maxM: known.length ? Math.max(...known) : null,
    gainM: gain,
    lossM: loss,
    gaps: z.length - known.length,
    samples: pts.map((x, i) => ({ distanceM: x.distanceM, lon: x.p[0], lat: x.p[1], elevationM: z[i] ?? null })),
  };
}

/** Elevation at a point: the installed or project elevation model, else the online Terrain Tiles. */
export async function elevationAnywhere(
  sample: (pts: Array<[number, number]>) => Promise<Array<number | null>>,
  env: OnlineEnv,
  p: LngLat,
): Promise<{ z: number | null; source: "dem" | "online" | null }> {
  const [local] = await sample([p]).catch(() => [null]);
  if (local !== null && local !== undefined) return { z: local, source: "dem" };
  if (!onlineAllowed(env)) return { z: null, source: null };
  const [z] = await onlineElevations([p]);
  return z === null || z === undefined ? { z: null, source: null } : { z, source: "online" };
}

// ------------------------------------------------------------------ basemap features

const KIND_OF_LAYER: Record<string, string> = {
  building: "Building",
  poi: "Point of interest",
  place: "Place",
  transportation: "Road or path",
  transportation_name: "Road or path",
  water: "Water",
  water_name: "Water",
  waterway: "Waterway",
  landuse: "Land use",
  landcover: "Land cover",
  park: "Park",
  aeroway: "Airport",
  boundary: "Boundary",
  housenumber: "Address",
  mountain_peak: "Peak",
};

/** What a basemap tile layer is, in words. */
export function basemapKind(sourceLayer: string): string {
  return KIND_OF_LAYER[sourceLayer] ?? sourceLayer.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());
}

/** Attributes worth showing for a basemap feature (names in other languages are left out). */
export function basemapProperties(p: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(p)) {
    if (v === null || v === "" || (k.startsWith("name") && k !== "name" && k !== "name:en") || k === "name_int" || k === "mvt_id" || k === "rank") continue;
    out[k] = v;
  }
  return out;
}

/** The most useful basemap feature among those under the pointer: named places and points of
 * interest first, then buildings, then anything with a name, then anything. */
export function pickBasemapFeature<T extends { sourceLayer?: string; properties: Record<string, unknown> }>(fs: T[]): T | undefined {
  const named = (f: T) => typeof f.properties.name === "string" && f.properties.name !== "";
  return (
    fs.find((f) => (f.sourceLayer === "poi" || f.sourceLayer === "place") && named(f)) ??
    fs.find((f) => f.sourceLayer === "building") ??
    fs.find(named) ??
    fs[0]
  );
}

// ------------------------------------------------------------------ OpenStreetMap data (Overpass)

const OVERPASS = ["https://overpass-api.de/api/interpreter", "https://maps.mail.ru/osm/tools/overpass/api/interpreter"];

export type OsmCategory = "buildings" | "roads" | "railways" | "water" | "waterways" | "landuse" | "pois" | "places" | "boundaries" | "custom";

/**
 * One category per OpenStreetMap layer of the installed data set (same names, same geometry),
 * so each of them can be fetched for any area. `maxKm2` caps the view area per request.
 */
export const OSM_CATEGORIES: Array<{ id: OsmCategory; label: string; maxKm2: number; geometry: "point" | "line" | "polygon" | "any" }> = [
  { id: "buildings", label: "Buildings", maxKm2: 12, geometry: "polygon" },
  { id: "roads", label: "Roads and paths", maxKm2: 40, geometry: "line" },
  { id: "railways", label: "Railways and trams", maxKm2: 300, geometry: "line" },
  { id: "water", label: "Water bodies", maxKm2: 150, geometry: "polygon" },
  { id: "waterways", label: "Waterways", maxKm2: 150, geometry: "line" },
  { id: "landuse", label: "Land use and parks", maxKm2: 40, geometry: "polygon" },
  { id: "pois", label: "Shops and amenities", maxKm2: 60, geometry: "point" },
  { id: "places", label: "Place names", maxKm2: 5000, geometry: "point" },
  { id: "boundaries", label: "Administrative boundaries", maxKm2: 400, geometry: "polygon" },
  { id: "custom", label: "Features with a tag (key=value)", maxKm2: 40, geometry: "any" },
];

/** The category for a data set layer such as "osm.buildings", if it comes from OpenStreetMap. */
export function osmCategoryOf(logicalId: string): OsmCategory | null {
  const id = logicalId.startsWith("osm.") ? logicalId.slice(4) : "";
  return OSM_CATEGORIES.some((c) => c.id === id && id !== "custom") ? (id as OsmCategory) : null;
}

/** Keep the features with the category's geometry (an unclosed lake outline is not a lake). */
export function keepGeometry<F extends { geometry?: unknown }>(cat: OsmCategory, features: F[]): F[] {
  const want = OSM_CATEGORIES.find((c) => c.id === cat)?.geometry ?? "any";
  if (want === "any") return features;
  const ok = want === "point" ? ["Point"] : want === "line" ? ["LineString"] : ["Polygon", "MultiPolygon"];
  return features.filter((f) => ok.includes((f.geometry as { type?: string } | undefined)?.type ?? ""));
}

/** Area of a lon/lat box in km² (spherical approximation). */
export function boxKm2(b: [number, number, number, number]): number {
  const R = 6371.0088;
  const rad = Math.PI / 180;
  return Math.abs(R * R * (b[2] - b[0]) * rad * (Math.sin(b[3] * rad) - Math.sin(b[1] * rad)));
}

const TAG = /^([A-Za-z0-9_:-]{1,60})(?:=([^"\\\]]{1,120}))?$/;

/** Overpass query for a category over a box (south, west, north, east). */
export function overpassQuery(cat: OsmCategory, b: [number, number, number, number], tag?: string): string {
  const box = `(${b[1].toFixed(6)},${b[0].toFixed(6)},${b[3].toFixed(6)},${b[2].toFixed(6)})`;
  let parts: string[];
  switch (cat) {
    case "buildings":
      parts = [`way["building"]${box}`, `relation["building"]["type"="multipolygon"]${box}`];
      break;
    case "roads":
      parts = [`way["highway"]${box}`];
      break;
    case "railways":
      parts = [`way["railway"~"^(rail|light_rail|tram|subway|narrow_gauge|monorail|funicular)$"]${box}`];
      break;
    case "water":
      parts = [`way["natural"="water"]${box}`, `relation["natural"="water"]["type"="multipolygon"]${box}`, `way["waterway"="riverbank"]${box}`, `way["landuse"="reservoir"]${box}`];
      break;
    case "waterways":
      parts = [`way["waterway"~"^(river|stream|canal|drain|ditch|brook)$"]${box}`];
      break;
    case "landuse":
      parts = [`way["landuse"]${box}`, `relation["landuse"]["type"="multipolygon"]${box}`, `way["leisure"="park"]${box}`, `relation["leisure"="park"]["type"="multipolygon"]${box}`, `way["natural"="wood"]${box}`];
      break;
    case "pois":
      parts = [`node["amenity"]${box}`, `node["shop"]${box}`, `node["tourism"]${box}`, `node["leisure"]${box}`];
      break;
    case "places":
      parts = [`node["place"~"^(city|town|village|hamlet|suburb|quarter|neighbourhood|locality|island)$"]${box}`];
      break;
    case "boundaries":
      // Districts down to wards: whole countries and states are too large to download by view.
      parts = [`relation["boundary"="administrative"]["admin_level"~"^([6-9]|10)$"]${box}`];
      break;
    default: {
      const m = TAG.exec((tag ?? "").trim());
      if (!m) throw new Error("Write the tag as key or key=value, for example amenity=school.");
      const sel = m[2] ? `["${m[1]}"="${m[2]}"]` : `["${m[1]}"]`;
      parts = [`node${sel}${box}`, `way${sel}${box}`, `relation${sel}["type"="multipolygon"]${box}`];
    }
  }
  return `[out:json][timeout:90];(${parts.join(";")};);out geom;`;
}

interface OsmElement {
  type: "node" | "way" | "relation";
  id: number;
  lat?: number;
  lon?: number;
  tags?: Record<string, string>;
  geometry?: Array<{ lat: number; lon: number } | null>;
  members?: Array<{ type: string; role: string; geometry?: Array<{ lat: number; lon: number } | null> }>;
}

const AREA_KEYS = ["building", "landuse", "natural", "leisure", "amenity", "area", "place", "man_made", "shop", "tourism"];

function isArea(tags: Record<string, string> | undefined, ring: number[][]): boolean {
  if (ring.length < 4) return false;
  const [a, z] = [ring[0] as number[], ring.at(-1) as number[]];
  if (a[0] !== z[0] || a[1] !== z[1]) return false;
  if (!tags) return false;
  if (tags.area === "no" || tags.highway || tags.barrier) return tags.area === "yes";
  if (tags.waterway && tags.waterway !== "riverbank") return false;
  return AREA_KEYS.some((k) => k in tags);
}

/** Join way pieces that share end points into closed rings. */
export function assembleRings(pieces: number[][][]): number[][][] {
  const rings: number[][][] = [];
  const left = pieces.filter((p) => p.length >= 2).map((p) => [...p]);
  const same = (a: number[] | undefined, b: number[] | undefined) => !!a && !!b && a[0] === b[0] && a[1] === b[1];
  while (left.length) {
    let ring = left.shift() as number[][];
    let grew = true;
    while (!same(ring[0], ring.at(-1)) && grew) {
      grew = false;
      for (let i = 0; i < left.length; i++) {
        const p = left[i] as number[][];
        if (same(ring.at(-1), p[0])) ring = [...ring, ...p.slice(1)];
        else if (same(ring.at(-1), p.at(-1))) ring = [...ring, ...[...p].reverse().slice(1)];
        else if (same(ring[0], p.at(-1))) ring = [...p, ...ring.slice(1)];
        else if (same(ring[0], p[0])) ring = [...[...p].reverse(), ...ring.slice(1)];
        else continue;
        left.splice(i, 1);
        grew = true;
        break;
      }
    }
    if (same(ring[0], ring.at(-1)) && ring.length >= 4) rings.push(ring);
  }
  return rings;
}

/** Overpass JSON to GeoJSON features (nodes as points, ways as lines or polygons, multipolygons). */
export function osmToGeoJSON(elements: OsmElement[]): { type: "FeatureCollection"; features: Array<Record<string, unknown>> } {
  const features: Array<Record<string, unknown>> = [];
  const props = (e: OsmElement) => ({ osm_id: `${e.type}/${e.id}`, ...(e.tags ?? {}) });
  const coords = (g: OsmElement["geometry"]) => (g ?? []).filter((x): x is { lat: number; lon: number } => !!x).map((x) => [x.lon, x.lat]);
  for (const e of elements) {
    if (e.type === "node" && e.lat !== undefined && e.lon !== undefined) {
      if (!e.tags) continue;
      features.push({ type: "Feature", properties: props(e), geometry: { type: "Point", coordinates: [e.lon, e.lat] } });
    } else if (e.type === "way") {
      const c = coords(e.geometry);
      if (c.length < 2) continue;
      const geometry = isArea(e.tags, c) ? { type: "Polygon", coordinates: [c] } : { type: "LineString", coordinates: c };
      features.push({ type: "Feature", properties: props(e), geometry });
    } else if (e.type === "relation" && e.members) {
      const outer = assembleRings(e.members.filter((m) => m.type === "way" && m.role !== "inner").map((m) => coords(m.geometry)));
      const inner = assembleRings(e.members.filter((m) => m.type === "way" && m.role === "inner").map((m) => coords(m.geometry)));
      if (!outer.length) continue;
      // Each inner ring goes with the first outer ring whose box contains it.
      type Box = [number, number, number, number];
      const boxOf = (r: number[][]): Box =>
        r.reduce<Box>((b, [x = 0, y = 0]) => [Math.min(b[0], x), Math.min(b[1], y), Math.max(b[2], x), Math.max(b[3], y)], [Infinity, Infinity, -Infinity, -Infinity]);
      const polys = outer.map((o) => ({ box: boxOf(o), rings: [o] }));
      for (const r of inner) {
        const b = boxOf(r);
        const host = polys.find((p) => p.box[0] <= b[0] && p.box[1] <= b[1] && p.box[2] >= b[2] && p.box[3] >= b[3]);
        host?.rings.push(r);
      }
      features.push({ type: "Feature", properties: props(e), geometry: { type: "MultiPolygon", coordinates: polys.map((p) => p.rings) } });
    }
  }
  return { type: "FeatureCollection", features };
}

/** Progress of an OpenStreetMap request: a try starting, or a wait after a busy reply. */
export interface OsmStatus {
  stage: "asking" | "busy";
  /** This try (1-based) and the most there will be. */
  attempt: number;
  of: number;
  /** After a busy reply: seconds until the next try. */
  waitS?: number;
}

const OSM_TRIES_PER_SERVER = 3;

function pause(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((res, rej) => {
    const t = setTimeout(res, ms);
    signal?.addEventListener("abort", () => {
      clearTimeout(t);
      rej(new Error("cancelled"));
    });
  });
}

/** Fetch OpenStreetMap features; retries busy servers with back-off, then tries the second server. */
export async function fetchOsm(query: string, onStatus?: (s: OsmStatus) => void, signal?: AbortSignal): Promise<OsmElement[]> {
  let last = "";
  const of = OVERPASS.length * OSM_TRIES_PER_SERVER;
  let n = 0;
  for (const server of OVERPASS) {
    for (let attempt = 0; attempt < OSM_TRIES_PER_SERVER; attempt++) {
      if (signal?.aborted) throw new Error("cancelled");
      n++;
      onStatus?.({ stage: "asking", attempt: n, of });
      try {
        const r = await fetch(server, { method: "POST", body: new URLSearchParams({ data: query }), signal });
        if (r.ok) {
          const j = (await r.json()) as { elements?: OsmElement[]; remark?: string };
          if (j.remark && /runtime error|timeout|out of memory/i.test(j.remark)) throw new Error("this view has too much data for one request: zoom in, or choose a smaller layer");
          return j.elements ?? [];
        }
        last = `HTTP ${r.status}`;
        if (r.status === 400) throw new Error("OpenStreetMap could not read the request");
        if (r.status !== 429 && r.status !== 502 && r.status !== 503 && r.status !== 504) {
          n += OSM_TRIES_PER_SERVER - attempt - 1;
          break;
        }
      } catch (e) {
        if (signal?.aborted) throw e;
        if (e instanceof Error && /too much data|could not read/.test(e.message)) throw e;
        last = e instanceof Error ? e.message : String(e);
      }
      if (n >= of) break;
      const wait = 2000 * 2 ** attempt;
      onStatus?.({ stage: "busy", attempt: n, of, waitS: Math.round(wait / 1000) });
      await pause(wait, signal);
    }
  }
  throw new Error(`OpenStreetMap's public server didn't answer after ${n} tries (${last}). Try again in a minute, or zoom in to ask for less data.`);
}
