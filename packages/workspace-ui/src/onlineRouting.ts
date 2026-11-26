/**
 * Directions, stop order and drive-time areas outside the installed region, from the public
 * Valhalla server run by FOSSGIS e.V. (OpenStreetMap data, the same engine as the installed
 * routing graph).
 *
 * Terms of use (https://www.fossgis.de/arbeitsgruppen/osm-server/nutzungsbedingungen/): third
 * parties may use it with attribution and a way to report map errors, at most one request per
 * second, without heavy use, and with no availability guarantee. Every request here goes through
 * one queue that keeps a second between requests, and only on a user action. Used only when
 * online services are allowed (see `onlineAllowed`).
 */
import type { Objective, OptimizeResult, RouteLeg, RouteResult, RouteStop, TravelMode } from "./data";

export const VALHALLA = "https://valhalla1.openstreetmap.de";
export const ONLINE_ROUTING_LABEL = "FOSSGIS Valhalla (online, OpenStreetMap data)";
export const ONLINE_ROUTING_TERMS = "https://www.fossgis.de/arbeitsgruppen/osm-server/nutzungsbedingungen/";
export const FIX_THE_MAP = "https://www.openstreetmap.org/fixthemap";
/** The server refuses longer routes. */
export const ONLINE_MAX_KM = 1500;

const COSTING: Record<TravelMode, string> = { car: "auto", walk: "pedestrian", bike: "bicycle" };

// ------------------------------------------------------------------ one request per second

let nextSlot = 0;

/** Wait for the next free slot; slots are at least one second apart for the whole app. */
export async function routingSlot(now: () => number = Date.now): Promise<number> {
  const t = now();
  const at = Math.max(t, nextSlot);
  nextSlot = at + 1000;
  if (at > t) await new Promise((r) => setTimeout(r, at - t));
  return at;
}

/** Valhalla's encoded polyline (precision 6) to [lon, lat] pairs. */
export function decodePolyline6(s: string): Array<[number, number]> {
  const out: Array<[number, number]> = [];
  let i = 0;
  let lat = 0;
  let lon = 0;
  const next = () => {
    let result = 0;
    let shift = 0;
    let b: number;
    do {
      b = s.charCodeAt(i++) - 63;
      result |= (b & 0x1f) << shift;
      shift += 5;
    } while (b >= 0x20 && i <= s.length);
    return result & 1 ? ~(result >> 1) : result >> 1;
  };
  while (i < s.length) {
    lat += next();
    lon += next();
    out.push([lon / 1e6, lat / 1e6]);
  }
  return out;
}

export class RoutingError extends Error {
  constructor(
    message: string,
    readonly code: number | null,
    readonly unreachable: boolean,
  ) {
    super(message);
  }
}

/** A readable message for Valhalla's error codes. */
export function routingMessage(code: number | null, status: number, raw: string): { text: string; unreachable: boolean } {
  if (code === 154 || code === 155) return { text: `too far for the online route service (up to ${ONLINE_MAX_KM.toLocaleString()} km)`, unreachable: false };
  if (code === 171 || code === 170) return { text: "no road or path near a stop", unreachable: true };
  if (code === 442 || code === 443) return { text: "no route between these places", unreachable: true };
  if (status === 429) return { text: "the online route service is busy; try again in a few seconds", unreachable: false };
  if (status >= 500) return { text: "the online route service is not answering; try again later", unreachable: false };
  return { text: raw || `the online route service refused the request (HTTP ${status})`, unreachable: false };
}

async function call<T>(path: string, body: unknown, signal?: AbortSignal): Promise<T> {
  await routingSlot();
  let r: Response;
  try {
    r = await fetch(`${VALHALLA}${path}`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body), signal });
  } catch (e) {
    if (signal?.aborted) throw e;
    throw new RoutingError("the online route service could not be reached; check the connection", null, false);
  }
  const j = (await r.json().catch(() => null)) as ({ error?: string; error_code?: number } & T) | null;
  if (!r.ok || !j || j.error_code) {
    const m = routingMessage(j?.error_code ?? null, r.status, j?.error ?? "");
    throw new RoutingError(m.text, j?.error_code ?? null, m.unreachable);
  }
  return j;
}

interface Trip {
  locations: Array<{ original_index?: number }>;
  legs: Array<{ shape: string; summary: { length: number; time: number } }>;
  summary: { length: number; time: number };
}

function body(stops: RouteStop[], mode: TravelMode, objective: Objective): Record<string, unknown> {
  const costing = COSTING[mode];
  return {
    locations: stops.map((s) => ({ lat: s.lat, lon: s.lon })),
    costing,
    ...(objective === "shortest" ? { costing_options: { [costing]: { shortest: true } } } : {}),
    directions_type: "none",
    units: "kilometers",
  };
}

function result(mode: TravelMode, objective: Objective, legs: RouteLeg[]): RouteResult {
  const ok = legs.filter((l) => l.reachable);
  const distanceM = ok.reduce((a, l) => a + (l.distanceM ?? 0), 0);
  const timeS = ok.reduce((a, l) => a + (l.timeS ?? 0), 0);
  return {
    mode,
    objective,
    costing: COSTING[mode],
    timeModel: "typical speeds, no live traffic",
    legs,
    reachable: ok.length === legs.length,
    distanceM,
    timeS,
    minutes: timeS / 60,
    unreachableLegs: legs.length - ok.length,
    data: { source: "online", osmRevision: "", osmTimestamp: "", graphVersion: "FOSSGIS", valhalla: VALHALLA.replace("https://", ""), region: "world" },
    warnings: [],
  };
}

const legOf = (from: number, l: Trip["legs"][number]): RouteLeg => ({
  from,
  to: from + 1,
  reachable: true,
  distanceM: l.summary.length * 1000,
  timeS: l.summary.time,
  minutes: l.summary.time / 60,
  shape: decodePolyline6(l.shape),
});

/**
 * Route through the stops in order. If the whole route fails because a place cannot be reached,
 * each leg is routed on its own, so the answer says which legs are unreachable.
 */
export async function onlineRoute(stops: RouteStop[], mode: TravelMode, objective: Objective, signal?: AbortSignal): Promise<RouteResult> {
  try {
    const j = await call<{ trip: Trip }>("/route", body(stops, mode, objective), signal);
    return result(mode, objective, j.trip.legs.map((l, i) => legOf(i, l)));
  } catch (e) {
    if (!(e instanceof RoutingError) || !e.unreachable || stops.length < 3) {
      if (e instanceof RoutingError && e.unreachable) return result(mode, objective, [{ from: 0, to: 1, reachable: false, shape: [], reason: e.message }]);
      throw e;
    }
  }
  const legs: RouteLeg[] = [];
  for (let i = 0; i < stops.length - 1; i++) {
    try {
      const j = await call<{ trip: Trip }>("/route", body([stops[i] as RouteStop, stops[i + 1] as RouteStop], mode, objective), signal);
      const leg = j.trip.legs[0];
      legs.push(leg ? legOf(i, leg) : { from: i, to: i + 1, reachable: false, shape: [], reason: "no route" });
    } catch (e) {
      if (!(e instanceof RoutingError) || !e.unreachable) throw e;
      legs.push({ from: i, to: i + 1, reachable: false, shape: [], reason: e.message });
    }
  }
  return result(mode, objective, legs);
}

/** A better order of the stops; the server keeps the first and the last stop in place. */
export async function onlineOptimize(stops: RouteStop[], mode: TravelMode, objective: Objective, signal?: AbortSignal): Promise<OptimizeResult> {
  const j = await call<{ trip: Trip }>("/optimized_route", body(stops, mode, objective), signal);
  const order = j.trip.locations.map((l, i) => l.original_index ?? i);
  const route = result(mode, objective, j.trip.legs.map((l, i) => legOf(i, l)));
  return {
    order,
    method: "heuristic",
    methodNote: "online optimiser (Valhalla); the first and last stops stay in place",
    metric: objective === "shortest" ? "metres" : "seconds",
    costBefore: Number.NaN,
    costAfter: objective === "shortest" ? route.distanceM : route.timeS,
    improved: order.some((o, i) => o !== i),
    route,
  };
}

/**
 * Areas reachable within the minutes (up to 4 contours, at most 120 minutes), as polygons with
 * a `minutes` attribute, largest first.
 */
export async function onlineIsochrones(
  origin: [number, number],
  mode: TravelMode,
  minutes: number[],
  signal?: AbortSignal,
): Promise<{ type: "FeatureCollection"; features: Array<{ type: "Feature"; properties: Record<string, unknown>; geometry: unknown }> }> {
  const cs = [...new Set(minutes.filter((m) => m > 0 && m <= 120).map((m) => Math.round(m)))].sort((a, b) => a - b).slice(0, 4);
  if (!cs.length) throw new Error("give between 1 and 120 minutes");
  const j = await call<{ features: Array<{ properties: { contour: number }; geometry: unknown }> }>(
    "/isochrone",
    { locations: [{ lat: origin[1], lon: origin[0] }], costing: COSTING[mode], contours: cs.map((time) => ({ time })), polygons: true },
    signal,
  );
  const features = j.features
    .map((f) => ({ type: "Feature" as const, properties: { minutes: f.properties.contour, mode, source: "FOSSGIS Valhalla, OpenStreetMap" }, geometry: f.geometry }))
    .sort((a, b) => b.properties.minutes - a.properties.minutes);
  return { type: "FeatureCollection", features };
}
