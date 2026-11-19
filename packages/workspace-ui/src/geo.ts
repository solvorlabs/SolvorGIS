/**
 * Geodesic measurement on the WGS84 ellipsoid (GeographicLib) and coordinate parsing/formatting.
 * Distances in metres, areas in square metres, bearings in degrees clockwise from north.
 */
import { Geodesic } from "geographiclib-geodesic";

export type LngLat = [number, number];

const WGS84 = Geodesic.WGS84;

/** Geodesic length of a polyline (metres). */
export function lineLength(points: LngLat[]): number {
  let total = 0;
  for (let i = 1; i < points.length; i++) {
    const [lon1, lat1] = points[i - 1] as LngLat;
    const [lon2, lat2] = points[i] as LngLat;
    total += WGS84.Inverse(lat1, lon1, lat2, lon2).s12 ?? 0;
  }
  return total;
}

/** Geodesic area (m², always positive) and perimeter (m) of a closed polygon ring. */
export function polygonArea(ring: LngLat[]): { area: number; perimeter: number } {
  const pts = ring.length > 1 && ring[0]?.[0] === ring.at(-1)?.[0] && ring[0]?.[1] === ring.at(-1)?.[1] ? ring.slice(0, -1) : ring;
  if (pts.length < 3) return { area: 0, perimeter: lineLength(pts) };
  const poly = WGS84.Polygon(false);
  for (const [lon, lat] of pts) poly.AddPoint(lat, lon);
  const r = poly.Compute(false, true);
  return { area: Math.abs(r.area ?? 0), perimeter: r.perimeter };
}

/** Initial geodesic bearing (0–360°) and distance from a to b. */
export function bearing(a: LngLat, b: LngLat): { bearing: number; distance: number } {
  const r = WGS84.Inverse(a[1], a[0], b[1], b[0]);
  return { bearing: (((r.azi1 ?? 0) % 360) + 360) % 360, distance: r.s12 ?? 0 };
}

export type DistanceUnits = "metric" | "imperial";

export function formatDistance(m: number, units: DistanceUnits = "metric"): string {
  if (units === "imperial") {
    const ft = m * 3.280839895;
    return ft < 5280 ? `${ft.toFixed(0)} ft` : `${(ft / 5280).toFixed(ft < 52800 ? 2 : 1)} mi`;
  }
  return m < 1000 ? `${m.toFixed(m < 10 ? 2 : 1)} m` : `${(m / 1000).toFixed(m < 10000 ? 3 : 2)} km`;
}

export function formatArea(m2: number, units: DistanceUnits = "metric"): string {
  if (units === "imperial") {
    const ac = m2 / 4046.8564224;
    return ac < 640 ? `${ac.toFixed(2)} acres` : `${(ac / 640).toFixed(3)} sq mi`;
  }
  if (m2 < 10_000) return `${m2.toFixed(1)} m²`;
  if (m2 < 1_000_000) return `${(m2 / 10_000).toFixed(2)} ha`;
  return `${(m2 / 1_000_000).toFixed(3)} km²`;
}

function dms(value: number, pos: string, neg: string): string {
  const hemi = value >= 0 ? pos : neg;
  const v = Math.abs(value);
  let d = Math.floor(v);
  let m = Math.floor((v - d) * 60);
  let s = (v - d - m / 60) * 3600;
  if (s >= 59.995) {
    s = 0;
    m += 1;
  }
  if (m >= 60) {
    m = 0;
    d += 1;
  }
  return `${d}°${String(m).padStart(2, "0")}′${s.toFixed(2).padStart(5, "0")}″${hemi}`;
}

export function formatCoordinate([lon, lat]: LngLat, style: "decimal_degrees" | "dms" = "decimal_degrees"): string {
  if (style === "dms") return `${dms(lat, "N", "S")} ${dms(lon, "E", "W")}`;
  return `${lat.toFixed(5)}, ${lon.toFixed(5)}`;
}

export type ParsedLocation =
  | { kind: "point"; lngLat: LngLat; note?: string }
  | { kind: "bbox"; bounds: [number, number, number, number] };

const NUM = String.raw`[-+]?\d+(?:[.,]\d+)?`;

function parseDmsPart(s: string): { value: number; hemi: string | null } | null {
  const m = s.trim().match(/^([-+]?\d+(?:\.\d+)?)\s*[°d:\s]\s*(?:(\d+(?:\.\d+)?)\s*['′m:\s]\s*)?(?:(\d+(?:\.\d+)?)\s*(?:["″]|'')?\s*)?([NSEW])?$/i);
  if (!m) return null;
  const deg = Number(m[1]);
  const v = Math.abs(deg) + Number(m[2] ?? 0) / 60 + Number(m[3] ?? 0) / 3600;
  const hemi = m[4]?.toUpperCase() ?? null;
  const neg = deg < 0 || hemi === "S" || hemi === "W";
  return { value: neg ? -v : v, hemi };
}

/**
 * Parse a typed location: "52.0116, 4.3571" (lat, lon), "lon=4.35 lat=52.01",
 * DMS such as 52°00′41.8″N 4°21′25.6″E, or "bbox w,s,e,n". Returns null when the text is
 * not a location. Two bare numbers are read as latitude, longitude unless that is impossible.
 */
export function parseLocation(text: string): ParsedLocation | null {
  const t = text.trim();
  if (!t) return null;
  const bbox = t.match(new RegExp(`^(?:bbox|extent)\\s*[:=]?\\s*(${NUM})\\s*[,\\s]\\s*(${NUM})\\s*[,\\s]\\s*(${NUM})\\s*[,\\s]\\s*(${NUM})$`, "i"));
  if (bbox) {
    const [w, s, e, n] = bbox.slice(1, 5).map((v) => Number((v ?? "").replace(",", ".")));
    if ([w, s, e, n].every((v) => Number.isFinite(v)) && Math.abs(s as number) <= 90 && Math.abs(n as number) <= 90 && (s as number) < (n as number)) {
      return { kind: "bbox", bounds: [w as number, s as number, e as number, n as number] };
    }
    return null;
  }
  const named = t.match(/lon(?:gitude)?\s*[:=]\s*([-+]?\d+(?:\.\d+)?).*?lat(?:itude)?\s*[:=]\s*([-+]?\d+(?:\.\d+)?)/i)
    ?? t.match(/lat(?:itude)?\s*[:=]\s*([-+]?\d+(?:\.\d+)?).*?lon(?:gitude)?\s*[:=]\s*([-+]?\d+(?:\.\d+)?)/i);
  if (named) {
    const lonFirst = /^\s*lon/i.test(t);
    const a = Number(named[1]);
    const b = Number(named[2]);
    const [lon, lat] = lonFirst ? [a, b] : [b, a];
    return Math.abs(lat) <= 90 && Math.abs(lon) <= 180 ? { kind: "point", lngLat: [lon, lat] } : null;
  }
  if (/[°′'″"dNSEW]/i.test(t) && !/^[-+]?\d+(?:\.\d+)?\s*[,;\s]\s*[-+]?\d+(?:\.\d+)?$/.test(t)) {
    const parts = t.split(/\s*[,;]\s*|\s+(?=[-+]?\d+\s*[°d])/).filter(Boolean);
    if (parts.length === 2) {
      const p1 = parseDmsPart(parts[0] as string);
      const p2 = parseDmsPart(parts[1] as string);
      if (p1 && p2) {
        let lat = p1.value;
        let lon = p2.value;
        if (p1.hemi && "EW".includes(p1.hemi)) [lat, lon] = [p2.value, p1.value];
        return Math.abs(lat) <= 90 && Math.abs(lon) <= 180 ? { kind: "point", lngLat: [lon, lat] } : null;
      }
    }
    return null;
  }
  const pair = t.match(new RegExp(`^(${NUM})\\s*[,;\\s]\\s*(${NUM})$`));
  if (!pair) return null;
  const a = Number((pair[1] ?? "").replace(/,(?=\d+$)/, "."));
  const b = Number((pair[2] ?? "").replace(/,(?=\d+$)/, "."));
  if (Math.abs(a) <= 90 && Math.abs(b) <= 180) return { kind: "point", lngLat: [b, a] };
  if (Math.abs(b) <= 90 && Math.abs(a) <= 180) {
    return { kind: "point", lngLat: [a, b], note: "Read as longitude, latitude because the first value is not a valid latitude." };
  }
  return null;
}
