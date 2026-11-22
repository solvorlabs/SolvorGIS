import { useState } from "react";
import { type ExportFormat, type RefreshState, errorText, formatBytes } from "../data";
import { type Workspace, useWs } from "../store";
import { addUserLayer, upsertDataset } from "../userdata";
import { ObservationChart, TimeDetails } from "./Imagery";

function PanelHead({ ws, title }: { ws: Workspace; title: string }) {
  return (
    <header className="panel-head">
      <h2>{title}</h2>
      <button data-tip="Close" type="button" className="icon-btn panel-close" aria-label="Close panel" onClick={() => ws.setState({ panel: null })}>
        ×
      </button>
    </header>
  );
}

const FORMATS: Array<{ f: ExportFormat; label: string }> = [
  { f: "gpkg", label: "GeoPackage" },
  { f: "geojson", label: "GeoJSON" },
  { f: "shapefile", label: "Shapefile (.zip)" },
  { f: "csv", label: "CSV (WKT)" },
  { f: "xlsx", label: "Excel (WKT)" },
  { f: "kml", label: "KML" },
  { f: "parquet", label: "GeoParquet" },
  { f: "fgb", label: "FlatGeobuf" },
];

function Detail({ k, v }: { k: string; v: unknown }) {
  const text = typeof v === "object" ? JSON.stringify(v) : String(v);
  return (
    <div>
      <dt>{k}</dt>
      <dd className={k === "pipeline" ? "mono" : undefined}>{text}</dd>
    </div>
  );
}

/** Properties, provenance (lineage), reprojection, export and refresh of a user dataset. */
export function DetailsPanel({ ws }: { ws: Workspace }) {
  const id = useWs(ws, (s) => s.detailsDatasetId);
  const rec = useWs(ws, (s) => (id ? s.datasets[id] : undefined));
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const [target, setTarget] = useState("EPSG:28992");
  const [format, setFormat] = useState<ExportFormat>("gpkg");
  const [msg, setMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [sched, setSched] = useState<RefreshState | null>(null);
  if (!rec) {
    return (
      <section className="panel" aria-label="Layer details">
        <PanelHead ws={ws} title="Details" />
        <p className="muted">Choose “Details” on a project layer.</p>
      </section>
    );
  }
  const data = transport.data;
  const run = async (fn: () => Promise<string | undefined>) => {
    setBusy(true);
    setMsg(null);
    try {
      const m = await fn();
      if (m) setMsg(m);
    } catch (e) {
      setMsg(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const refresh = rec.source?.refresh;
  const schedule = sched ?? refresh ?? { mode: "manual" };
  return (
    <section className="panel details-panel" aria-label="Layer details" data-testid="details-panel">
      <PanelHead ws={ws} title={rec.name} />
      <dl className="kv">
        <div><dt>Type</dt><dd>{rec.kind === "raster" ? `Raster · ${rec.raster?.width} × ${rec.raster?.height} · ${rec.raster?.bands} band(s)` : `${rec.geometryType} · ${rec.featureCount.toLocaleString()} features`}</dd></div>
        <div><dt>CRS</dt><dd data-testid="details-crs">{rec.epsg ? `EPSG:${rec.epsg}` : rec.crsName} · {rec.crsName}</dd></div>
        {rec.bbox && <div><dt>Bounds</dt><dd>{rec.bbox.map((v) => v.toFixed(5)).join(", ")}</dd></div>}
        {rec.raster && <div><dt>Storage</dt><dd>{formatBytes(rec.raster.bytes)} COG · NoData {rec.raster.nodata ?? "none"}</dd></div>}
        <div><dt>Revision</dt><dd data-testid="details-revision">{rec.revision}</dd></div>
        <div><dt>Fields</dt><dd>{rec.fields.map((f) => `${f.name} (${f.type})`).join(", ") || "none"}</dd></div>
      </dl>
      <h3>Time</h3>
      <TimeDetails ws={ws} rec={rec} />
      {rec.time?.field && rec.fields.some((f) => f.name === "element") && <ObservationChart ws={ws} rec={rec} />}
      <h3>Lineage</h3>
      <ol className="lineage" data-testid="lineage" aria-label="Lineage">
        {rec.lineage.map((l, i) => (
          <li key={i} data-op={l.op}>
            <strong>{l.op}</strong> <span className="muted">{l.at}</span>
            {l.detail && (
              <dl className="kv compact">
                {Object.entries(l.detail).map(([k, v]) => (
                  <Detail key={k} k={k} v={v} />
                ))}
              </dl>
            )}
          </li>
        ))}
      </ol>
      {data && rec.source && (
        <>
          <h3>Service refresh</h3>
          <p className="muted" data-testid="refresh-state">
            {rec.source.kind.toUpperCase()} · last {refresh?.lastStatus ?? "—"} {refresh?.lastAttempt ?? ""}
            {refresh?.lastError ? ` · ${refresh.lastError}` : ""}
          </p>
          <div className="mapping">
            <select value={schedule.mode} aria-label="Refresh schedule" onChange={(e) => setSched({ ...schedule, mode: e.target.value as RefreshState["mode"] })}>
              <option value="manual">On request</option>
              <option value="interval">Every …</option>
              <option value="daily">Daily at …</option>
            </select>
            {schedule.mode === "interval" && (
              <input type="number" min={1} value={schedule.intervalMinutes ?? 60} onChange={(e) => setSched({ ...schedule, intervalMinutes: Number(e.target.value) })} aria-label="Minutes" style={{ width: 70 }} />
            )}
            {schedule.mode === "daily" && <input type="time" value={schedule.dailyAt ?? "06:00"} onChange={(e) => setSched({ ...schedule, dailyAt: e.target.value })} aria-label="Time of day" />}
            <button data-tip="Save the refresh schedule"
              type="button"
              className="btn"
              disabled={busy || readOnly}
              onClick={() =>
                run(async () => {
                  const r = await data.schedule(projectId, rec.id, { ...schedule, utcOffsetMinutes: -new Date().getTimezoneOffset() });
                  upsertDataset(ws, r);
                  return "Schedule saved.";
                })
              }
            >
              Save schedule
            </button>
            <button data-tip="Fetch the latest data now"
              type="button"
              className="btn primary"
              disabled={busy || transport.offline}
              data-testid="refresh-now"
              onClick={() =>
                run(async () => {
                  const r = await data.refresh(projectId, rec.id);
                  upsertDataset(ws, r.dataset);
                  return r.message;
                })
              }
            >
              Refresh now
            </button>
          </div>
        </>
      )}
      {data && !readOnly && rec.kind === "vector" && (
        <>
          <h3>Reproject</h3>
          <div className="mapping">
            <input value={target} onChange={(e) => setTarget(e.target.value)} aria-label="Target CRS" />
            <button data-tip="Save a copy in another CRS"
              type="button"
              className="btn"
              disabled={busy}
              data-testid="reproject"
              onClick={() =>
                run(async () => {
                  const r = await data.reproject(projectId, rec.id, target);
                  addUserLayer(ws, r, false);
                  ws.setState({ detailsDatasetId: r.id });
                  return `Created ${r.name}.`;
                })
              }
            >
              Reproject to new layer
            </button>
          </div>
          {rec.source && (
            <button data-tip="Copy into the project to edit"
              type="button"
              className="btn"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  const r = await data.reproject(projectId, rec.id, rec.epsg ? `EPSG:${rec.epsg}` : rec.crsWkt, `${rec.name} (working copy)`);
                  addUserLayer(ws, r, false);
                  return `Created ${r.name}; it can be edited.`;
                })
              }
            >
              Make editable working copy
            </button>
          )}
        </>
      )}
      {data && (
        <>
          <h3>Export</h3>
          <div className="mapping">
            {rec.kind === "raster" ? (
              <span>GeoTIFF (cloud optimised)</span>
            ) : (
              <select value={format} onChange={(e) => setFormat(e.target.value as ExportFormat)} aria-label="Export format">
                {FORMATS.map((f) => (
                  <option key={f.f} value={f.f}>
                    {f.label}
                  </option>
                ))}
              </select>
            )}
            <button data-tip="Save the layer as a file"
              type="button"
              className="btn"
              disabled={busy}
              data-testid="export"
              onClick={() =>
                run(async () => {
                  const r = await data.exportLayer(projectId, rec.id, rec.kind === "raster" ? "geotiff" : format);
                  const fresh = await data.get(projectId, rec.id);
                  upsertDataset(ws, fresh);
                  return r.message;
                })
              }
            >
              Export
            </button>
          </div>
        </>
      )}
      {msg && (
        <p className="service-message" role="status" data-testid="details-message">
          {msg}
        </p>
      )}
    </section>
  );
}
