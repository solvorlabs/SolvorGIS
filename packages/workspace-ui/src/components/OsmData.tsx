/**
 * Data for areas outside the installed region, in Browse Data:
 *
 * - `AreaData`: one card per data set layer with its online equivalent for the current view.
 *   OpenStreetMap layers download through the Overpass API and are imported into the project as
 *   editable layers with the data set's style; elevation downloads the Copernicus DEM for the
 *   view (for the terrain tools); imagery and hillshade point to the online imagery search and
 *   the Terrain basemap; population opens the online WorldPop tools.
 * - `OsmData`: any OpenStreetMap tag (key or key=value) for the current view, anywhere.
 */
import type { MapLayer } from "@solvor/contracts";
import { useState } from "react";
import type { DatasetRecord } from "../data";
import { coverage, isActive, startDownload, useDownload } from "../downloads";
import { notify } from "../notify";
import { OSM_CATEGORIES, type OsmCategory, boxKm2, fetchOsm, keepGeometry, onlineAllowed, osmCategoryOf, osmToGeoJSON, overpassQuery } from "../online";
import { type Panel, type Workspace, useWs } from "../store";
import { addUserLayer, importFeatures } from "../userdata";
import { DownloadStatus } from "./DownloadStatus";
import { GuideLink } from "./Guides";

type Box = [number, number, number, number];

/** What to expect, shown before an OpenStreetMap download starts. */
export const OSM_EXPECT = "Usually 5–30 seconds; up to a minute when OpenStreetMap's public server is busy.";

/** The download key of an OpenStreetMap layer (or tag). */
export const osmKey = (cat: OsmCategory, tag?: string) => (tag ? `osm:tag:${tag.trim()}` : `osm:${cat}`);

/** Download one category (or a tag) for the view and add it to the project, in the download queue. */
export function startOsmDownload(ws: Workspace, cat: OsmCategory, opts: { tag?: string; label: string; style?: MapLayer["style"] }): void {
  const b = ws.getState().mapApi?.bounds() as Box | undefined;
  if (!b) return;
  startDownload(ws, {
    key: osmKey(cat, opts.tag),
    label: opts.label,
    panel: "browse",
    queue: "osm",
    bbox: b,
    cancellable: true,
    text: "Asking OpenStreetMap…",
    run: async (step) => {
      const elements = await fetchOsm(
        overpassQuery(cat, b, opts.tag),
        (st) =>
          st.stage === "asking"
            ? step.set("working", st.attempt === 1 ? "Asking OpenStreetMap…" : `Asking OpenStreetMap again (try ${st.attempt} of ${st.of})…`)
            : step.set("busy", `OpenStreetMap's public server is busy. Trying again in a few seconds (try ${st.attempt + 1} of ${st.of} next)…`),
        step.signal,
      );
      const all = osmToGeoJSON(elements);
      const fc = { ...all, features: keepGeometry(cat, all.features) };
      if (!fc.features.length) return { text: `OpenStreetMap has no ${opts.label} in this area.` };
      if (step.signal.aborted) throw new Error("cancelled");
      step.set("saving", `Received ${fc.features.length.toLocaleString()} features. Saving to your project…`);
      const name = `${opts.label} (OpenStreetMap)`.slice(0, 120);
      const r = await importFeatures(ws, fc, name, `osm-${cat}.geojson`, opts.style ? { style: opts.style } : undefined);
      const box = r.dataset.bbox;
      return {
        text: `Added ${name}: ${r.imported.toLocaleString()} features.`,
        action: box ? { label: "Zoom to them", run: () => ws.getState().mapApi?.fitBounds(box as Box) } : undefined,
      };
    },
  });
}

/** Largest view for one elevation download, in degrees on each side (the server's limit). */
export const ELEVATION_MAX_DEG = 1;

export function elevationTooBig(b: Box | null | undefined): boolean {
  return !b || b[2] - b[0] > ELEVATION_MAX_DEG || b[3] - b[1] > ELEVATION_MAX_DEG;
}

/**
 * Copernicus DEM GLO-30 for the current view, stored in the project (hidden on the map), so the
 * terrain tools (slope, aspect, hillshade, contours, watersheds…) can use it anywhere.
 */
export async function addElevationForView(ws: Workspace): Promise<DatasetRecord> {
  const s = ws.getState();
  const b = s.mapApi?.bounds() as Box | undefined;
  const eo = s.transport.data?.eo;
  if (!b || !eo?.elevationForArea) throw new Error("elevation downloads are not available here");
  if (elevationTooBig(b)) throw new Error(`zoom in: up to ${ELEVATION_MAX_DEG}° on each side (about 100 km)`);
  const r = await eo.elevationForArea(s.projectId, { aoi: b });
  addUserLayer(ws, r.dataset, false, { visible: false });
  notify(`Added ${r.dataset.name} for this view (hidden on the map). Use it in Analyze for slope, contours, watersheds and more, and in Terrain.`, {
    tone: "success",
    ms: 10000,
    action: { label: "Open Analyze", run: () => ws.setState({ panel: "analyze" }) },
  });
  return r.dataset;
}

export const ELEVATION_KEY = "elevation";
export const ELEVATION_EXPECT = "Usually under a minute.";

/** Get elevation for the view as a tracked download (shared by Browse Data, Analyze and Terrain). */
export function startElevation(ws: Workspace, panel: Panel): void {
  const b = ws.getState().mapApi?.bounds() as Box | undefined;
  startDownload(ws, {
    key: ELEVATION_KEY,
    label: "Elevation for this view",
    panel,
    bbox: b,
    text: "Cutting the Copernicus elevation model to this view…",
    run: async () => {
      const rec = await addElevationForView(ws);
      return { text: `Added ${rec.name} (hidden on the map). Use it in Analyze and Terrain.`, told: true };
    },
  });
}

function useView(ws: Workspace): Box | null {
  useWs(ws, (s) => s.doc.views[0]); // re-render when the map moves
  useWs(ws, (s) => s.zoom);
  return ws.getState().mapApi?.bounds() ?? null;
}

const areaText = (km2: number) => (km2 < 10 ? km2.toFixed(1) : Math.round(km2).toLocaleString());

/** One data set layer and how to get it for the current view. */
function AreaCard({ ws, d, view }: { ws: Workspace; d: ReturnType<Workspace["getState"]>["catalog"]["datasets"][number]; view: Box | null }) {
  const readOnly = useWs(ws, (s) => s.readOnly);
  const datasets = useWs(ws, (s) => s.datasets);
  const cat = osmCategoryOf(d.logicalId);
  const key = cat ? osmKey(cat) : d.kind === "elevation" ? ELEVATION_KEY : `none:${d.logicalId}`;
  const dl = useDownload(ws, key);
  const busy = isActive(dl);
  const km2 = view ? boxKm2(view) : 0;
  const limit = OSM_CATEGORIES.find((c) => c.id === cat)?.maxKm2 ?? 0;

  let source: string;
  let action: { label: string; tip: string; run: () => void; disabled?: boolean } | null = null;
  let note: string | null = null;
  let have: DatasetRecord | undefined;
  if (cat) {
    source = "OpenStreetMap, from the Overpass API (online)";
    const tooBig = km2 > limit;
    // Already in the project for (most of) this view: say so, and offer to get it again.
    have = view ? Object.values(datasets).find((x) => x.name === `${d.title} (OpenStreetMap)` && x.bbox && coverage(view, x.bbox as Box) >= 0.5) : undefined;
    note = tooBig ? `Zoom in: up to ${limit.toLocaleString()} km² at a time (the view is about ${areaText(km2)} km²).` : busy || dl?.stage === "done" ? null : OSM_EXPECT;
    action = {
      label: busy ? "Downloading…" : have ? "Get again" : "Get for this view",
      tip: "Download for the current view and add to the project",
      disabled: busy || tooBig || !view || readOnly,
      run: () => startOsmDownload(ws, cat, { label: d.title, style: d.defaultStyle as MapLayer["style"] }),
    };
  } else if (d.kind === "raster" && /sentinel|imagery|truecolou?r/i.test(`${d.logicalId} ${d.title}`)) {
    source = "Sentinel-2 scenes from public catalogues (online)";
    action = { label: "Find scenes for this view", tip: "Search satellite scenes for the current view", run: () => ws.setState({ panel: "imagery" }) };
    note = "For a quick backdrop, the Satellite basemap shows a cloudless mosaic everywhere.";
  } else if (d.kind === "raster" && /hillshade/i.test(`${d.logicalId} ${d.title}`)) {
    source = "AWS Terrain Tiles (online)";
    action = {
      label: "Use the Terrain basemap",
      tip: "Show hillshade from online elevation tiles",
      run: () => {
        const s = ws.getState();
        if (s.readOnly) ws.setState({ doc: { ...s.doc, basemap: "terrain" } });
        else s.update((doc) => ({ ...doc, basemap: "terrain" }));
      },
    };
  } else if (d.kind === "elevation") {
    source = "Copernicus DEM GLO-30, 30 m (online)";
    const big = elevationTooBig(view);
    note = big
      ? `Zoom in: up to ${ELEVATION_MAX_DEG}° on each side (about 100 km). Profiles and 3D use online elevation automatically.`
      : `Profiles and 3D use online elevation automatically. Add it to the project for the terrain tools: slope, contours, watersheds and more. ${ELEVATION_EXPECT}`;
    action = {
      label: busy ? "Downloading…" : "Get elevation for this view",
      tip: "Download the elevation model for the current view into the project",
      disabled: busy || big || readOnly,
      run: () => startElevation(ws, "browse"),
    };
  } else if (d.kind === "population") {
    source = "WorldPop, 100 m (online)";
    note = "Count people in the view or in your areas, or add a population map of the view.";
    action = { label: "Open population tools", tip: "Population for this area from WorldPop", run: () => ws.setState({ panel: "population" }) };
  } else {
    source = "Not available for this area";
    note = "This layer is only in the installed data set.";
  }

  return (
    <li className="catalog-item area-item" data-testid="area-item" data-dataset={d.logicalId}>
      <div className="catalog-title">
        <strong>{d.title}</strong>
        <span className="badge">{d.kind === "raster" ? "Raster" : d.kind === "population" ? "Population" : d.kind === "elevation" ? "Elevation" : d.geometryType}</span>
      </div>
      <p className="muted small">{source}</p>
      {have && !busy && dl?.stage !== "done" && (
        <p className="small" data-testid="area-have">
          Already in your project for this area.{" "}
          <button type="button" className="link-btn" onClick={() => ws.getState().mapApi?.fitBounds(have.bbox as Box)}>
            Zoom to it
          </button>
        </p>
      )}
      {note && <p className={`small ${cat && km2 > limit ? "warning" : "muted"}`}>{note}</p>}
      {action && (
        <div className="catalog-actions">
          <button type="button" className={`btn ${cat || d.kind === "elevation" ? "primary" : ""}`} disabled={action.disabled} onClick={action.run} data-tip={action.tip} data-testid="area-get">
            {action.label}
          </button>
        </div>
      )}
      <DownloadStatus d={cat || d.kind === "elevation" ? dl : undefined} testId="area-message" />
    </li>
  );
}

/** Every data set layer, for the current view, from online sources. */
export function AreaData({ ws }: { ws: Workspace }) {
  const catalog = useWs(ws, (s) => s.catalog);
  const transport = useWs(ws, (s) => s.transport);
  const network = useWs(ws, (s) => s.network);
  const view = useView(ws);
  if (!transport.data) return null;
  if (!onlineAllowed({ network, transport })) {
    return (
      <section className="osm-data" aria-labelledby="area-data-h">
        <h3 id="area-data-h">Data for this area</h3>
        <p className="muted">Data for this view is downloaded from online sources, so it needs a connection. Your own files work offline.</p>
      </section>
    );
  }
  return (
    <section className="osm-data" aria-labelledby="area-data-h" data-testid="area-data">
      <h3 id="area-data-h">Data for this area</h3>
      <p className="muted">
        Layers for the area you are looking at, from free online sources. They are saved in the project, so they can
        be styled, edited, analysed and used offline.
      </p>
      <ul className="catalog" aria-label="Data for this area">
        {catalog.datasets.map((d) => (
          <AreaCard key={d.logicalId} ws={ws} d={d} view={view} />
        ))}
      </ul>
      <p className="osm-note muted">OpenStreetMap data © OpenStreetMap contributors (ODbL), from the public Overpass API (fair use).</p>
      <GuideLink id="osm-data" />
    </section>
  );
}

/** Any OpenStreetMap tag for the current view. */
export function OsmData({ ws }: { ws: Workspace }) {
  const network = useWs(ws, (s) => s.network);
  const transport = useWs(ws, (s) => s.transport);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const view = useView(ws);
  const [tag, setTag] = useState("");
  const [asked, setAsked] = useState("osm:tag:");
  const dl = useDownload(ws, asked);
  const busy = isActive(dl) && dl?.key === osmKey("custom", tag);
  if (!transport.data || readOnly || !onlineAllowed({ network, transport })) return null;
  const km2 = view ? boxKm2(view) : 0;
  const limit = OSM_CATEGORIES.find((c) => c.id === "custom")?.maxKm2 ?? 40;
  const tooBig = km2 > limit;
  const get = () => {
    setAsked(osmKey("custom", tag));
    startOsmDownload(ws, "custom", { tag, label: tag.trim() });
  };
  return (
    <section className="osm-data" aria-labelledby="osm-data-h" data-testid="osm-data">
      <h3 id="osm-data-h">Any OpenStreetMap tag</h3>
      <p className="muted">Download features with a tag in the current view, anywhere in the world, for example amenity=school or shop.</p>
      <div className="osm-form">
        <label className="field">
          Tag
          <input value={tag} onChange={(e) => setTag(e.target.value)} placeholder="amenity=school" data-testid="osm-tag" onKeyDown={(e) => e.key === "Enter" && tag.trim() && !tooBig && !busy && get()} />
        </label>
      </div>
      <p className={tooBig ? "warning" : "muted"} data-testid="osm-area">
        View: about {areaText(km2)} km². {tooBig ? `Zoom in: up to ${limit} km² for a tag.` : OSM_EXPECT}
      </p>
      <div className="catalog-actions">
        <button type="button" className="btn" disabled={busy || tooBig || !view || !tag.trim()} onClick={get} data-testid="osm-get" data-tip="Download from OpenStreetMap and add to the project">
          {busy ? "Downloading…" : "Get data"}
        </button>
      </div>
      <DownloadStatus d={dl} testId="osm-message" />
      <GuideLink id="osm-data" />
    </section>
  );
}
