/**
 * Population outside the installed region, from the WorldPop API v3 (University of Southampton;
 * WorldPop Global2 R2025A, 100 m grid, CC BY 4.0): people inside polygons and population grids
 * (GeoTIFF) for an area, for any year 2015-2030.
 *
 * Used without a key, within the anonymous limits: 1,000 requests a day, 60 a minute, 3 at once,
 * areas up to 100,000 km², grids up to 12.5 million cells, at most 1,000 polygons per request.
 * Requests are sent one after another, only on a user action, and only when online services
 * are allowed (`onlineAllowed`).
 */
export const WORLDPOP = "https://api.worldpop.org/v3";
export const WORLDPOP_LABEL = "WorldPop Global2 R2025A, 100 m (online)";
export const WORLDPOP_CITATION = "WorldPop R2025A v1, DOI 10.5258/SOTON/WP00839, CC BY 4.0";
export const WORLDPOP_FIRST_YEAR = 2015;
export const WORLDPOP_LAST_YEAR = 2030;
export const WORLDPOP_MAX_KM2 = 100_000;
export const WORLDPOP_MAX_CELLS = 12_500_000;
export const WORLDPOP_MAX_FEATURES = 1000;

/** The current year, kept within the years WorldPop covers. */
export function defaultPopulationYear(now = new Date()): number {
  return Math.min(WORLDPOP_LAST_YEAR, Math.max(WORLDPOP_FIRST_YEAR, now.getUTCFullYear()));
}

let chain: Promise<unknown> = Promise.resolve();

/** One request at a time, in order. */
function queued<T>(f: () => Promise<T>): Promise<T> {
  const next = chain.then(f, f);
  chain = next.catch(() => undefined);
  return next;
}

/** A readable message for WorldPop's error answers. */
export function worldpopMessage(status: number, body: { error?: string; message?: string } | null): string {
  const code = body?.error ?? "";
  if (code === "area_limit_exceeded") return `the area is too large for the population service (up to ${WORLDPOP_MAX_KM2.toLocaleString()} km²); zoom in`;
  if (code === "raster_too_large") return "the population grid would be too large; zoom in or choose 1 km cells";
  if (code === "rate_limit_exceeded") return "the population service's daily limit is used up; try again tomorrow";
  if (status === 429) return "the population service is busy; try again in a minute";
  if (code === "no_data") return "WorldPop has no population data for this area";
  if (status >= 500) return "the population service is not answering; try again later";
  return body?.message ?? `the population service refused the request (HTTP ${status})`;
}

async function post(path: string, body: unknown, signal?: AbortSignal): Promise<Response> {
  return queued(async () => {
    let r: Response;
    try {
      r = await fetch(`${WORLDPOP}${path}`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body), signal });
    } catch (e) {
      if (signal?.aborted) throw e;
      throw new Error("the population service could not be reached; check the connection", { cause: e });
    }
    if (!r.ok) throw new Error(worldpopMessage(r.status, (await r.json().catch(() => null)) as { error?: string; message?: string } | null));
    return r;
  });
}

export type Box = [number, number, number, number];

export function boxPolygon(b: Box): { type: "Polygon"; coordinates: number[][][] } {
  return { type: "Polygon", coordinates: [[[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]], [b[0], b[1]]]] };
}

/** People inside one polygon. */
export async function populationIn(geojson: unknown, year: number, signal?: AbortSignal): Promise<{ total: number | null; areaKm2: number }> {
  const j = (await (await post("/population", { geojson, year }, signal)).json()) as { total_population: number | null; area_km2: number };
  return { total: j.total_population, areaKm2: j.area_km2 };
}

export interface ZoneCount {
  index: number;
  name?: string;
  total: number | null;
  areaKm2: number;
  density: number | null;
}

/** People inside each polygon of a collection (at most 1,000), in the collection's order. */
export async function populationByZone(
  fc: { type: "FeatureCollection"; features: Array<{ geometry: unknown; properties?: Record<string, unknown> | null }> },
  year: number,
  signal?: AbortSignal,
): Promise<{ total: number | null; zones: ZoneCount[] }> {
  const polys = fc.features.map((f, index) => ({ f, index })).filter(({ f }) => /Polygon$/.test((f.geometry as { type?: string } | null)?.type ?? ""));
  if (!polys.length) throw new Error("the layer has no areas (polygons)");
  if (polys.length > WORLDPOP_MAX_FEATURES) throw new Error(`the layer has ${polys.length.toLocaleString()} areas; the population service counts up to ${WORLDPOP_MAX_FEATURES.toLocaleString()} at a time`);
  const features = polys.map(({ f, index }) => ({ type: "Feature", id: String(index), properties: { id: String(index) }, geometry: f.geometry }));
  const j = (await (await post("/batch", { features: { type: "FeatureCollection", features }, year }, signal)).json()) as {
    total: { total_population: number | null };
    features: Array<{ id: string; area_km2: number; total_population: number | null; population_density: number | null }>;
  };
  const zones = j.features.map((z) => ({ index: Number(z.id), total: z.total_population, areaKm2: z.area_km2, density: z.population_density }));
  return { total: j.total.total_population, zones: zones.sort((a, b) => a.index - b.index) };
}

/** Cells of a population grid of a box at a resolution, for the size check before asking. */
export function gridCells(areaKm2: number, resolution: "100m" | "1km"): number {
  return resolution === "100m" ? areaKm2 * 100 : areaKm2;
}

/** A population grid (people per cell, float32 GeoTIFF, EPSG:4326) of a box. */
export async function populationGrid(b: Box, year: number, resolution: "100m" | "1km", signal?: AbortSignal): Promise<{ file: File; total: number | null }> {
  const r = await post("/raster", { geojson: boxPolygon(b), year, resolution }, signal);
  const total = Number(r.headers.get("X-Total-Population"));
  const blob = await r.blob();
  return { file: new File([blob], `worldpop_population_${year}_${resolution}.tif`, { type: "image/tiff" }), total: Number.isFinite(total) ? total : null };
}
