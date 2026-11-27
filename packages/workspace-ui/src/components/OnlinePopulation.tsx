/**
 * Population for areas outside the installed region (or without an installed population
 * product), from the WorldPop API: a population grid for the current view, the people in the
 * view, and the people in each area of a polygon layer (as a copy of the layer with a
 * population column).
 */
import { useState } from "react";
import { isActive, startDownload, useDownload } from "../downloads";
import { boxKm2 } from "../online";
import {
  WORLDPOP_CITATION,
  WORLDPOP_FIRST_YEAR,
  WORLDPOP_LABEL,
  WORLDPOP_LAST_YEAR,
  WORLDPOP_MAX_CELLS,
  WORLDPOP_MAX_KM2,
  boxPolygon,
  defaultPopulationYear,
  gridCells,
  populationByZone,
  populationGrid,
  populationIn,
} from "../onlinePopulation";
import { type Workspace, useWs } from "../store";
import { importFeatures, importFile } from "../userdata";
import { DownloadStatus } from "./DownloadStatus";
import { GuideLink } from "./Guides";

type Box = [number, number, number, number];
const YEARS = Array.from({ length: WORLDPOP_LAST_YEAR - WORLDPOP_FIRST_YEAR + 1 }, (_, i) => WORLDPOP_FIRST_YEAR + i);
const people = (n: number | null) => (n === null ? "no data" : Math.round(n).toLocaleString());

export function OnlinePopulation({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const datasets = useWs(ws, (s) => s.datasets);
  const readOnly = useWs(ws, (s) => s.readOnly);
  useWs(ws, (s) => s.doc.views[0]); // re-render when the map moves
  const [year, setYear] = useState(defaultPopulationYear());
  const [resolution, setResolution] = useState<"100m" | "1km">("100m");
  const [zones, setZones] = useState("");
  const dlView = useDownload(ws, "pop:view");
  const dlGrid = useDownload(ws, "pop:grid");
  const dlZones = useDownload(ws, "pop:zones");
  const busy = isActive(dlView) ? "view" : isActive(dlGrid) ? "grid" : isActive(dlZones) ? "zones" : null;
  const [zoneResult, setZoneResult] = useState<{ name: string; total: number | null; rows: Array<{ label: string; total: number | null }> } | null>(null);
  const data = transport.data;
  const view = ws.getState().mapApi?.bounds() as Box | undefined;
  const km2 = view ? boxKm2(view) : 0;
  const cells = gridCells(km2, resolution);
  const tooBig = km2 > WORLDPOP_MAX_KM2;
  const gridTooBig = tooBig || cells > WORLDPOP_MAX_CELLS;
  const polygons = Object.values(datasets).filter((d) => d.kind === "vector" && d.geometryType.toLowerCase().includes("polygon"));

  // Each request is tracked as a download, so its status stays while other panels are open.
  const grid = () => {
    if (!view) return;
    const b = view;
    startDownload(ws, {
      key: "pop:grid",
      label: "Population map",
      bbox: b,
      cancellable: true,
      text: "Asking WorldPop for a population map of the view… (usually 5–30 seconds)",
      run: async (step) => {
        const g = await populationGrid(b, year, resolution, step.signal);
        const name = `Population ${year} (WorldPop, ${resolution === "100m" ? "100 m" : "1 km"})`;
        step.set("saving", "Received the population map. Saving to your project…");
        // Tagged as population, so it is not offered as an elevation model.
        const r = await importFile(ws, g.file, name, { style: { colormap: "viridis" } }, { provider: "WorldPop API v3", kind: "population", units: `people per ${resolution === "100m" ? "100 m" : "1 km"} cell`, year });
        return { text: `Added ${name}: ${people(g.total)} people in the view.`, action: r.dataset.bbox ? { label: "Zoom to it", run: () => ws.getState().mapApi?.fitBounds(r.dataset.bbox as Box) } : undefined };
      },
    });
  };

  const inView = () => {
    if (!view) return;
    const b = view;
    startDownload(ws, {
      key: "pop:view",
      label: "People in the view",
      bbox: b,
      cancellable: true,
      text: "Counting people in the view with WorldPop… (usually a few seconds)",
      run: async (step) => {
        const r = await populationIn(boxPolygon(b), year, step.signal);
        return { text: `${people(r.total)} people in the view (${Math.round(r.areaKm2).toLocaleString()} km², ${year}).` };
      },
    });
  };

  const byZone = () => {
    const rec = datasets[zones];
    if (!rec || !data) return;
    startDownload(ws, {
      key: "pop:zones",
      label: `People in ${rec.name}`,
      bbox: (rec.bbox as Box | null) ?? undefined,
      cancellable: true,
      text: "Counting people in each area with WorldPop… (usually 5–30 seconds)",
      run: (step) => countZones(rec, step.signal),
    });
  };

  const countZones = async (rec: (typeof datasets)[string], signal: AbortSignal): Promise<{ text: string }> => {
    if (!data) throw new Error("the project's layers are not available here");
    const fc = (await (await fetch(data.geojsonUrl(projectId, rec.id, rec.revision), { signal })).json()) as {
      type: "FeatureCollection";
      features: Array<{ type: "Feature"; geometry: unknown; properties: Record<string, unknown> | null }>;
    };
    const r = await populationByZone(fc, year, signal);
    const label = (i: number) => {
      const p = fc.features[i]?.properties ?? {};
      const n = p.name ?? p.NAME ?? p.title ?? p.minutes;
      return n !== undefined && n !== null ? String(n) : `Area ${i + 1}`;
    };
    setZoneResult({ name: rec.name, total: r.total, rows: r.zones.map((z) => ({ label: label(z.index), total: z.total })) });
    // A copy of the layer with the counts, for styling, tables and analysis.
    const counted = new Map(r.zones.map((z) => [z.index, z]));
    const out = {
      type: "FeatureCollection" as const,
      features: fc.features
        .map((f, i) => ({ f, z: counted.get(i) }))
        .filter(({ z }) => !!z)
        .map(({ f, z }) => ({ ...f, properties: { ...(f.properties ?? {}), population: z?.total === null ? null : Math.round((z?.total ?? 0) * 10) / 10, density_km2: z?.density === null ? null : Math.round((z?.density ?? 0) * 10) / 10, pop_year: year } })),
    };
    const total = `${people(r.total)} people summed over ${r.zones.length} areas of ${rec.name} (${year})`;
    if (!readOnly && !signal.aborted) {
      const name = `${rec.name}: population ${year}`.slice(0, 120);
      await importFeatures(ws, out, name, "population.geojson", { opacity: 0.6 });
      return { text: `${total}. Added ${name}, with a population column.` };
    }
    return { text: `${total}.` };
  };

  return (
    <section className="osm-data" aria-labelledby="pop-online-h" data-testid="population-online">
      <h3 id="pop-online-h">Population here (online)</h3>
      <p className="muted small">
        {WORLDPOP_LABEL}. People per 100 m cell; {WORLDPOP_CITATION}. Free use without an account, up to 1,000 requests a day.
      </p>
      <label className="field">
        Year
        <select value={year} onChange={(e) => setYear(Number(e.target.value))} aria-label="Population year">
          {YEARS.map((y) => (
            <option key={y} value={y}>
              {y}
              {y > new Date().getUTCFullYear() ? " (projection)" : ""}
            </option>
          ))}
        </select>
      </label>
      <h4>This view</h4>
      <p className={tooBig ? "warning small" : "muted small"}>
        About {Math.round(km2).toLocaleString()} km². {tooBig ? `Zoom in: up to ${WORLDPOP_MAX_KM2.toLocaleString()} km².` : ""}
      </p>
      <div className="catalog-actions">
        <button type="button" className="btn" disabled={!!busy || tooBig || !view} onClick={() => void inView()} data-testid="pop-online-view">
          {busy === "view" ? "Counting…" : "Count people in the view"}
        </button>
      </div>
      <DownloadStatus d={dlView} testId="pop-online-view-total" />
      {!readOnly && data && (
        <>
          <label className="field">
            Grid cells
            <select value={resolution} onChange={(e) => setResolution(e.target.value as "100m" | "1km")} aria-label="Grid cells">
              <option value="100m">100 m (detailed)</option>
              <option value="1km">1 km (large areas)</option>
            </select>
          </label>
          {gridTooBig && !tooBig && <p className="warning small">Too many cells for one grid: zoom in or choose 1 km cells.</p>}
          <div className="catalog-actions">
            <button type="button" className="btn primary" disabled={!!busy || gridTooBig || !view} onClick={() => void grid()} data-testid="pop-online-grid">
              {busy === "grid" ? "Downloading…" : "Add population map of the view"}
            </button>
          </div>
          <DownloadStatus d={dlGrid} testId="pop-online-grid-status" />
          <h4>People in areas</h4>
          <label className="field">
            Areas
            <select value={zones} onChange={(e) => setZones(e.target.value)} aria-label="Areas to count">
              <option value="">Choose a polygon layer of the project…</option>
              {polygons.map((d) => (
                <option key={d.id} value={d.id}>
                  {d.name}
                </option>
              ))}
            </select>
          </label>
          {polygons.length === 0 && <p className="muted small">Draw areas, import a file, find a reachable area or get boundaries in Browse Data first.</p>}
          <div className="catalog-actions">
            <button type="button" className="btn" disabled={!!busy || !zones} onClick={() => void byZone()} data-testid="pop-online-zones">
              {busy === "zones" ? "Counting…" : "Count people in each area"}
            </button>
          </div>
          <DownloadStatus d={dlZones} testId="pop-online-zones-status" />
          <p className="muted small">A cell counts when its centre is inside the area. Up to 1,000 areas at a time.</p>
        </>
      )}
      {zoneResult && (
        <div data-testid="pop-online-zone-result">
          <p className="small">
            {zoneResult.name} ({year}): <strong>{people(zoneResult.total)}</strong> people summed over the areas
            {zoneResult.rows.length > 1 ? " (where areas overlap, as drive-time areas do, the same people count in each)" : ""}
          </p>
          <ul className="small">
            {zoneResult.rows.slice(0, 12).map((r, i) => (
              <li key={i}>
                {r.label}: {people(r.total)}
              </li>
            ))}
            {zoneResult.rows.length > 12 && <li className="muted">and {zoneResult.rows.length - 12} more in the new layer's table</li>}
          </ul>
        </div>
      )}
      <GuideLink id="anywhere" />
    </section>
  );
}
