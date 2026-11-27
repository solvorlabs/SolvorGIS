/**
 * Analyze tools that need region data (the road graph, the population grid), run through the
 * online services when their inputs are outside the installed region:
 *
 * - drive-time areas and service areas: FOSSGIS Valhalla isochrones (approximate polygons);
 * - origin-destination matrix: FOSSGIS Valhalla `sources_to_targets` (up to 50 × 50);
 * - population in areas: WorldPop counts per polygon;
 * - population map: a WorldPop grid of the view.
 *
 * The population tools also go online inside the region when the installed data set has no
 * population product.
 *
 * Results are imported as project layers, like a job's output.
 */
import type { TravelMode, Objective } from "./data";
import { boxKm2, outsideRegion } from "./online";
import { ONLINE_ROUTING_LABEL, onlineIsochrones, onlineMatrix } from "./onlineRouting";
import {
  WORLDPOP_FIRST_YEAR,
  WORLDPOP_LABEL,
  WORLDPOP_LAST_YEAR,
  WORLDPOP_MAX_CELLS,
  WORLDPOP_MAX_KM2,
  defaultPopulationYear,
  gridCells,
  populationByZone,
  populationGrid,
} from "./onlinePopulation";
import type { Workspace } from "./store";
import { importFeatures, importFile } from "./userdata";

type Spec = Record<string, unknown> & { tool: string; options?: Record<string, unknown> };
type Ref = { kind: string; id?: string; logicalId?: string };
type FC = { type: "FeatureCollection"; features: Array<{ type: "Feature"; geometry: { type: string; coordinates: unknown } | null; properties: Record<string, unknown> | null }> };

export const ONLINE_TOOLS = ["isochrone", "serviceArea", "odMatrix", "population", "populationMap"];
const POPULATION_TOOLS = ["population", "populationMap"];

/** True when the installed data set has a population product. */
export function hasInstalledPopulation(ws: Workspace): boolean {
  return ws.getState().catalog.datasets.some((d) => d.kind === "population");
}

/** True when the map view is outside the installed region. */
function viewAway(ws: Workspace): boolean {
  const b = ws.getState().mapApi?.bounds();
  return !!b && outsideRegion([(b[0] + b[2]) / 2, (b[1] + b[3]) / 2], ws.getState().catalog.region.bbox);
}

/** True when the tool, used in the current view, would run through an online service. */
export function onlineHere(ws: Workspace, tool: string): boolean {
  if (!ONLINE_TOOLS.includes(tool)) return false;
  return viewAway(ws) || (POPULATION_TOOLS.includes(tool) && !hasInstalledPopulation(ws));
}

/** What the tool does when it runs online (shown in place of the installed tool's description). */
export function onlineDescription(tool: string, region: string, away: boolean): string | null {
  const where = away ? `Outside ${region}` : "Without an installed population product";
  switch (tool) {
    case "isochrone":
      return `${where}: areas reachable within travel times (or distances) from one origin, from the public FOSSGIS route planner. Approximate polygons, one request a second.`;
    case "serviceArea":
      return `${where}: approximate reachable areas from the public FOSSGIS route planner, not exact roads. The footprint buffer is not used.`;
    case "odMatrix":
      return `${where}: travel time and distance from every origin to every destination in your own layers, from the public FOSSGIS route planner (up to 50 × 50).`;
    case "population":
      return `${where}: residents in each area of one of your polygon layers, from WorldPop online (total population, years ${WORLDPOP_FIRST_YEAR}–${WORLDPOP_LAST_YEAR}). The result is a copy of the layer with a population column.`;
    case "populationMap":
      return `${where}: a WorldPop map of the view, people per 100 m cell (1 km cells for large views), total population, years ${WORLDPOP_FIRST_YEAR}–${WORLDPOP_LAST_YEAR}.`;
    default:
      return null;
  }
}

/** The message for an online tool used in a chain or batch, which run on this device only. */
export function chainMessage(title: string, region: string): string {
  return `Here ${title} runs through an online service, which chains and batches cannot use. Run it on its own, then choose its result as the input of the next tool. (Inside ${region}, with installed data, chains and batches work.)`;
}

function yearOf(spec: Spec): number {
  const y = (spec.year as number | undefined) ?? defaultPopulationYear();
  if (y < WORLDPOP_FIRST_YEAR || y > WORLDPOP_LAST_YEAR) throw new Error(`WorldPop online has years ${WORLDPOP_FIRST_YEAR} to ${WORLDPOP_LAST_YEAR}: choose a year in that range, or leave it empty.`);
  return y;
}

/** A representative point of a geometry: the point itself, else the middle of its box. */
export function placeOf(g: { type: string; coordinates: unknown } | null): [number, number] | null {
  if (!g) return null;
  if (g.type === "Point") return g.coordinates as [number, number];
  const flat: number[][] = [];
  const walk = (c: unknown) => {
    if (Array.isArray(c) && typeof c[0] === "number") flat.push(c as number[]);
    else if (Array.isArray(c)) c.forEach(walk);
  };
  walk(g.coordinates);
  if (!flat.length) return null;
  const xs = flat.map((p) => p[0] ?? 0);
  const ys = flat.map((p) => p[1] ?? 0);
  return [(Math.min(...xs) + Math.max(...xs)) / 2, (Math.min(...ys) + Math.max(...ys)) / 2];
}

function datasetBox(ws: Workspace, r: unknown): [number, number, number, number] | null {
  const ref = r as Ref | undefined;
  if (ref?.kind !== "dataset" || !ref.id) return null;
  return ws.getState().datasets[ref.id]?.bbox ?? null;
}

/** True when the tool would run outside the installed region and so needs the online services. */
export function needsOnline(ws: Workspace, spec: Spec): boolean {
  if (!ONLINE_TOOLS.includes(spec.tool)) return false;
  const region = ws.getState().catalog.region.bbox;
  const away = (b: [number, number, number, number] | null) => !!b && outsideRegion([(b[0] + b[2]) / 2, (b[1] + b[3]) / 2], region);
  if (spec.tool === "isochrone" || spec.tool === "serviceArea") {
    const o = spec.origin as [number, number] | undefined;
    return !!o && outsideRegion(o, region);
  }
  if (spec.tool === "odMatrix") return away(datasetBox(ws, spec.origins)) || away(datasetBox(ws, spec.destinations));
  if (spec.tool === "populationMap") {
    const b = (spec.options?.aoi as [number, number, number, number] | undefined) ?? ws.getState().mapApi?.bounds() ?? null;
    return away(b) || !hasInstalledPopulation(ws);
  }
  const zones = datasetBox(ws, spec.zones);
  return away(zones) || (!!zones && !hasInstalledPopulation(ws));
}

async function features(ws: Workspace, r: unknown, aoi: [number, number, number, number] | null): Promise<{ name: string; fc: FC }> {
  const s = ws.getState();
  const ref = r as Ref | undefined;
  const rec = ref?.kind === "dataset" && ref.id ? s.datasets[ref.id] : undefined;
  if (!rec || !s.transport.data) throw new Error("outside the installed region, choose one of the project's own layers");
  const fc = (await (await fetch(s.transport.data.geojsonUrl(s.projectId, rec.id, rec.revision))).json()) as FC;
  if (aoi) fc.features = fc.features.filter((f) => {
    const p = placeOf(f.geometry);
    return !!p && p[0] >= aoi[0] && p[0] <= aoi[2] && p[1] >= aoi[1] && p[1] <= aoi[3];
  });
  return { name: rec.name, fc };
}

/** Run the tool online and add its result to the project; returns a message for the panel. */
export async function runOnline(ws: Workspace, spec: Spec): Promise<string> {
  const aoi = (spec.options?.aoi as [number, number, number, number] | undefined) ?? null;
  const out = spec.options?.outputName as string | undefined;
  const mode = (spec.mode as TravelMode | undefined) ?? "car";
  if (spec.tool === "isochrone" || spec.tool === "serviceArea") {
    const o = spec.origin as [number, number];
    const byDistance = !!spec.byDistance;
    const cs = (spec.contours as number[] | undefined) ?? [10];
    const fc = await onlineIsochrones(o, mode, cs, undefined, byDistance);
    const unit = byDistance ? "km" : "min";
    const name = (out ?? `Reachable in ${cs.join(", ")} ${unit} (${mode}), online`).slice(0, 120);
    await importFeatures(ws, fc, name, "reachable-area.geojson", { style: { color: "#3b82c4", outlineColor: "#1f5f99" }, opacity: 0.45 });
    return `${name}: added. ${spec.tool === "serviceArea" ? "Outside the installed roads this is an approximate area, not exact reachable roads. " : ""}From ${ONLINE_ROUTING_LABEL}.`;
  }
  if (spec.tool === "odMatrix") {
    const a = await features(ws, spec.origins, aoi);
    const b = await features(ws, spec.destinations, aoi);
    const label = (spec.labelField as string | undefined) ?? null;
    const pts = (f: FC) => f.features.map((x, i) => ({ p: placeOf(x.geometry), name: label && x.properties?.[label] !== undefined ? String(x.properties[label]) : String(x.properties?.name ?? i + 1) })).filter((x): x is { p: [number, number]; name: string } => !!x.p);
    const oa = pts(a.fc);
    const db = pts(b.fc);
    const cells = await onlineMatrix(oa.map((x) => x.p), db.map((x) => x.p), mode, (spec.objective as Objective | undefined) ?? "fastest");
    const fc = {
      type: "FeatureCollection" as const,
      features: cells.map((c) => ({
        type: "Feature" as const,
        properties: { origin: oa[c.from]?.name, destination: db[c.to]?.name, minutes: c.minutes === null ? null : Math.round(c.minutes * 10) / 10, km: c.km === null ? null : Math.round(c.km * 100) / 100, reachable: c.minutes !== null },
        geometry: { type: "LineString", coordinates: [oa[c.from]?.p, db[c.to]?.p] },
      })),
    };
    const name = (out ?? `Travel matrix ${a.name} → ${b.name} (${mode}), online`).slice(0, 120);
    await importFeatures(ws, fc, name, "travel-matrix.geojson", { style: { color: "#7a4f9a", width: 1 } });
    const unreachable = cells.filter((c) => c.minutes === null).length;
    return `${name}: ${cells.length.toLocaleString()} trips${unreachable ? `, ${unreachable} unreachable` : ""}. From ${ONLINE_ROUTING_LABEL}.`;
  }
  if (spec.tool === "populationMap") {
    if ((spec.field ?? "total") !== "total") throw new Error("Online population maps have the total population only: choose Total population. Female, male and age groups need an installed population product.");
    if (spec.style === "density") throw new Error("Online population maps give people per cell: choose People per cell.");
    const year = yearOf(spec);
    const b = aoi ?? (ws.getState().mapApi?.bounds() as [number, number, number, number] | undefined) ?? null;
    if (!b) throw new Error("the map view is not ready yet");
    const km2 = boxKm2(b);
    if (km2 > WORLDPOP_MAX_KM2) throw new Error(`Zoom in: an online population map covers up to ${WORLDPOP_MAX_KM2.toLocaleString()} km² (this view is about ${Math.round(km2).toLocaleString()} km²).`);
    const resolution = gridCells(km2, "100m") <= WORLDPOP_MAX_CELLS ? "100m" : "1km";
    const cell = resolution === "100m" ? "100 m" : "1 km";
    const g = await populationGrid(b, year, resolution);
    const name = (out ?? `Population ${year} (WorldPop, ${cell})`).slice(0, 120);
    // Tagged as population, so it is not offered as an elevation model.
    await importFile(ws, g.file, name, { style: { colormap: "viridis" } }, { provider: "WorldPop API v3", kind: "population", units: `people per ${cell} cell`, year });
    return `${name}: added, ${g.total === null ? "no data" : Math.round(g.total).toLocaleString()} people in the area, people per ${cell} cell. From ${WORLDPOP_LABEL}.`;
  }
  // population in areas
  const z = await features(ws, spec.zones, aoi);
  const year = yearOf(spec);
  const fields = (spec.fields as string[] | undefined) ?? ["total"];
  const onlyTotal = fields.some((f) => f !== "total") ? " Online counts have the total population only." : "";
  const r = await populationByZone(z.fc, year);
  const counted = new Map(r.zones.map((x) => [x.index, x]));
  const fc = {
    type: "FeatureCollection" as const,
    features: z.fc.features
      .map((f, i) => ({ f, c: counted.get(i) }))
      .filter(({ c }) => !!c)
      .map(({ f, c }) => ({ ...f, properties: { ...(f.properties ?? {}), population: c?.total === null ? null : Math.round((c?.total ?? 0) * 10) / 10, pop_year: year } })),
  };
  const name = (out ?? `Population ${year} in ${z.name}`).slice(0, 120);
  await importFeatures(ws, fc, name, "population.geojson", { opacity: 0.6 });
  return `${name}: ${r.total === null ? "no data" : Math.round(r.total).toLocaleString()} people summed over ${r.zones.length} areas${r.zones.length > 1 ? " (people in overlapping areas count in each)" : ""}. Counts per area are in the new layer.${onlyTotal} From ${WORLDPOP_LABEL}.`;
}
