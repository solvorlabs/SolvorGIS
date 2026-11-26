import { useRef, useState } from "react";
import { type ImportOptions, type ImportResult, type LayerProbe, type ProbeReport, type RasterProbe, type ServiceCapabilities, type ServiceKind, errorText, formatBytes } from "../data";
import { type Workspace, useWs } from "../store";
import { HostError } from "../transport";
import { addUserLayer, upsertDataset } from "../userdata";
import { WeatherImport } from "./Imagery";
import { GuideLink } from "./Guides";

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

interface Choice {
  include: boolean;
  name: string;
  crs: string;
  x: string;
  y: string;
  wkt: string;
}

interface Pending {
  uploadId: string;
  report: ProbeReport;
  url?: string;
  choices: Record<string, Choice>;
}

function crsText(c: LayerProbe["crs"] | RasterProbe["crs"]): string {
  if (!c) return "unknown";
  const code = c.epsg ? `EPSG:${c.epsg}` : c.name || "custom";
  const how = c.method === "authority" ? "declared" : c.method === "match" ? `matched ${c.confidence ?? ""}%` : c.method === "columns" ? "assumed from lon/lat columns" : c.method === "geoparquet" ? "GeoParquet default" : c.method;
  return `${code} (${how})`;
}

/** Import review: one row per layer/raster with the choices the import needs. */
function ImportReview({ ws, pending, onDone }: { ws: Workspace; pending: Pending; onDone: () => void }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const [choices, setChoices] = useState(pending.choices);
  const [busy, setBusy] = useState(false);
  const [results, setResults] = useState<Array<{ key: string; result?: ImportResult; error?: string; needsCrs?: boolean }>>([]);
  const set = (key: string, patch: Partial<Choice>) => setChoices((c) => ({ ...c, [key]: { ...(c[key] as Choice), ...patch } }));
  const items: Array<LayerProbe | RasterProbe> = [...pending.report.layers, ...pending.report.rasters];

  const run = async () => {
    if (!transport.data) return;
    setBusy(true);
    const out: typeof results = [];
    // Each layer is imported independently: one failure never blocks the others.
    for (const it of items) {
      const c = choices[it.key];
      if (!c?.include) continue;
      const opts: ImportOptions = {
        key: it.key,
        name: c.name || undefined,
        ...(c.crs.trim() ? { crs: c.crs.trim() } : {}),
        ...("tabular" in it && it.tabular ? { xColumn: c.x || undefined, yColumn: c.y || undefined, wktColumn: c.wkt || undefined } : {}),
      };
      try {
        const r = pending.url ? await transport.data.importUrl(projectId, pending.url, opts) : await transport.data.import(projectId, pending.uploadId, opts);
        addUserLayer(ws, r.dataset);
        out.push({ key: it.key, result: r });
      } catch (e) {
        out.push({ key: it.key, error: errorText(e), needsCrs: e instanceof HostError && e.code === "invalid_crs" });
      }
      setResults([...out]);
    }
    setBusy(false);
    const ok = out.filter((r) => r.result).length;
    ws.getState().announce(`${ok} of ${out.length} imported.`);
  };

  return (
    <div className="import-review" data-testid="import-review">
      <h3>
        {pending.report.source} <span className="muted">{pending.report.bytes ? formatBytes(pending.report.bytes) : ""}</span>
      </h3>
      {pending.report.issues.length > 0 && (
        <ul className="issues" aria-label="Problems found">
          {pending.report.issues.map((i, n) => (
            <li key={n} className={i.severity}>
              {i.message}
            </li>
          ))}
        </ul>
      )}
      {items.map((it) => {
        const c = choices[it.key] as Choice;
        const isRaster = "width" in it;
        const tab = !isRaster && (it as LayerProbe).tabular;
        const res = results.find((r) => r.key === it.key);
        return (
          <fieldset key={it.key} className="import-item" data-testid="import-item" aria-label={`Import ${it.destination}`}>
            <legend>
              <label className="check">
                <input type="checkbox" checked={c.include} onChange={(e) => set(it.key, { include: e.target.checked })} aria-label={`Include ${isRaster ? it.destination : (it as LayerProbe).layer}`} />
                {isRaster ? it.destination : (it as LayerProbe).layer} <span className="badge">{it.driver}</span>
              </label>
            </legend>
            <dl className="kv compact">
              {isRaster ? (
                <>
                  <div><dt>Size</dt><dd>{(it as RasterProbe).width} × {(it as RasterProbe).height} · {(it as RasterProbe).bands} band(s) · {(it as RasterProbe).dataType}</dd></div>
                  <div><dt>NoData</dt><dd>{(it as RasterProbe).nodata ?? "none"}</dd></div>
                  <div><dt>Resolution</dt><dd>{(it as RasterProbe).resolution.map((r) => r.toPrecision(4)).join(" × ")}</dd></div>
                  <div><dt>Layout</dt><dd>{(it as RasterProbe).isCog ? "Cloud Optimized GeoTIFF" : "converted to COG on import"}</dd></div>
                  <div><dt>Dates</dt><dd>{(it as RasterProbe).dates.length ? (it as RasterProbe).dates.join("; ") : "none in metadata"}</dd></div>
                </>
              ) : (
                <>
                  <div><dt>Geometry</dt><dd>{(it as LayerProbe).geometryType}</dd></div>
                  <div><dt>Features</dt><dd>{(it as LayerProbe).featureCount?.toLocaleString() ?? "?"}</dd></div>
                  <div><dt>Checked</dt><dd data-testid="probe-counts">{(it as LayerProbe).checked.toLocaleString()} · {(it as LayerProbe).emptyGeometries} empty · {(it as LayerProbe).invalidGeometries} invalid</dd></div>
                  <div><dt>Fields</dt><dd>{(it as LayerProbe).fields.map((f) => `${f.name} (${f.type})`).join(", ") || "none"}</dd></div>
                </>
              )}
              <div><dt>CRS</dt><dd data-testid="probe-crs">{crsText(it.crs)}</dd></div>
            </dl>
            {tab && (
              <div className="mapping" aria-label="Coordinate columns">
                {(["x", "y", "wkt"] as const).map((k) => (
                  <label key={k} className="field inline">
                    {k === "x" ? "X / longitude" : k === "y" ? "Y / latitude" : "WKT"}
                    <select value={c[k]} onChange={(e) => set(it.key, { [k]: e.target.value })}>
                      <option value="">—</option>
                      {tab.columns.map((col) => (
                        <option key={col} value={col}>
                          {col}
                        </option>
                      ))}
                    </select>
                  </label>
                ))}
              </div>
            )}
            <div className="mapping">
              <label className="field inline">
                Name
                <input value={c.name} onChange={(e) => set(it.key, { name: e.target.value })} aria-label="Destination layer name" />
              </label>
              <label className="field inline">
                CRS
                <input value={c.crs} placeholder={it.crs?.epsg ? `EPSG:${it.crs.epsg}` : "EPSG:28992"} onChange={(e) => set(it.key, { crs: e.target.value })} aria-label="Coordinate reference system" />
              </label>
            </div>
            {!isRaster && (it as LayerProbe).sample.length > 0 && (
              <details>
                <summary>Sample rows</summary>
                <div className="sample-scroll">
                  <table className="sample">
                    <thead>
                      <tr>{(it as LayerProbe).fields.slice(0, 8).map((f) => <th key={f.name}>{f.name}</th>)}</tr>
                    </thead>
                    <tbody>
                      {(it as LayerProbe).sample.slice(0, 5).map((r, n) => (
                        <tr key={n}>{(it as LayerProbe).fields.slice(0, 8).map((f) => <td key={f.name}>{String(r[f.name] ?? "")}</td>)}</tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </details>
            )}
            {res?.result && (
              <div className="import-result ok" role="status" data-testid="import-result">
                Imported {res.result.imported.toLocaleString()} of {res.result.read.toLocaleString()} · {res.result.skipped} skipped
                {res.result.issues.length > 0 && (
                  <details open={res.result.issues.some((i) => i.severity === "error")}>
                    <summary>{res.result.issues.length + res.result.moreIssues} issue(s)</summary>
                    <table className="issues-table" data-testid="issue-table">
                      <thead>
                        <tr><th>Row</th><th>Field</th><th>Problem</th></tr>
                      </thead>
                      <tbody>
                        {res.result.issues.slice(0, 200).map((i, n) => (
                          <tr key={n} className={i.severity}>
                            <td>{i.row ?? ""}</td>
                            <td>{i.field ?? ""}</td>
                            <td>{i.message}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </details>
                )}
              </div>
            )}
            {res?.error && (
              <p className="import-result error" role="alert" data-testid="import-error">
                {res.error}
                {res.needsCrs && " — enter the CRS above and import again."}
              </p>
            )}
          </fieldset>
        );
      })}
      <div className="catalog-actions">
        <button data-tip="Import the chosen files" type="button" className="btn primary" disabled={busy} onClick={run} data-testid="import-run">
          {busy ? "Importing…" : "Import"}
        </button>
        <button data-tip="Close the import list" type="button" className="btn" onClick={onDone}>
          Done
        </button>
      </div>
    </div>
  );
}

function initialChoices(r: ProbeReport): Record<string, Choice> {
  const out: Record<string, Choice> = {};
  for (const l of r.layers) out[l.key] = { include: true, name: l.destination, crs: "", x: l.tabular?.xColumn ?? "", y: l.tabular?.yColumn ?? "", wkt: l.tabular?.wktColumn ?? "" };
  for (const ra of r.rasters) out[ra.key] = { include: true, name: ra.destination, crs: "", x: "", y: "", wkt: "" };
  return out;
}

const SERVICE_KINDS: Array<{ kind: ServiceKind; label: string; hint: string }> = [
  { kind: "wms", label: "WMS (map images)", hint: "https://example.org/wms" },
  { kind: "wfs", label: "WFS (features)", hint: "https://example.org/wfs" },
  { kind: "ogcapi", label: "OGC API – Features", hint: "https://example.org/ogcapi" },
  { kind: "rest", label: "REST / JSON feed", hint: "https://example.org/api/stations.json" },
  { kind: "stac", label: "STAC catalogue search", hint: "https://example.org/stac" },
  { kind: "xyz", label: "Raster tiles (XYZ)", hint: "https://tiles.example.org/{z}/{x}/{y}.png" },
  { kind: "vectortiles", label: "Vector tiles (XYZ)", hint: "https://tiles.example.org/{z}/{x}/{y}.pbf" },
  { kind: "pmtiles", label: "PMTiles archive", hint: "https://example.org/data.pmtiles" },
];

/** Connect a web service: capabilities → choose a layer → add (live) or snapshot. */
function ServiceConnect({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const [kind, setKind] = useState<ServiceKind>("wms");
  const [url, setUrl] = useState("");
  const [caps, setCaps] = useState<ServiceCapabilities | null>(null);
  const [choice, setChoice] = useState("");
  const [name, setName] = useState("");
  const [date, setDate] = useState("");
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const data = transport.data;
  if (!data) return null;
  const connect = async () => {
    setBusy(true);
    setMessage(null);
    setCaps(null);
    try {
      if (kind === "stac") {
        setCaps({ stac: true });
      } else {
        const c = await data.capabilities(kind, url.trim());
        setCaps(c);
        const first = kind === "wms" ? c.layers?.[0]?.name : kind === "wfs" ? c.types?.[0]?.name : kind === "ogcapi" ? c.collections?.[0]?.id : "";
        setChoice(first ?? "");
      }
    } catch (e) {
      setMessage(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const add = async () => {
    setBusy(true);
    setMessage(null);
    try {
      const body: Record<string, unknown> = { kind, url: url.trim(), name: name || undefined };
      if (kind === "wms") body.layer = choice;
      if (kind === "wfs") body.typeName = choice;
      if (kind === "ogcapi") body.collection = choice;
      if (kind === "rest") body.mapping = caps?.mapping;
      if (kind === "stac") body.query = { datetime: date || undefined, bbox: ws.getState().mapApi?.bounds(), maxItems: 200 };
      const r = await data.addService(projectId, body);
      if (r.dataset) addUserLayer(ws, r.dataset);
      const svc = r.source;
      if (svc) {
        const title = name || svc.title || svc.layer || kind.toUpperCase();
        ws.getState().setTree((t) => [{ kind: "layer", id: `lyr-svc-${Math.random().toString(36).slice(2, 10)}`, name: title, source: { service: svc }, visible: true, opacity: 1 }, ...t]);
        ws.getState().announce(`${title} added to the map.`);
      }
      setMessage(r.dataset ? `Added ${r.dataset.name} (${r.dataset.featureCount.toLocaleString()} features).` : "Added to the map.");
    } catch (e) {
      setMessage(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const options: Array<{ id: string; title: string }> =
    kind === "wms" ? (caps?.layers ?? []).map((l) => ({ id: l.name, title: l.title })) :
    kind === "wfs" ? (caps?.types ?? []).map((t) => ({ id: t.name, title: t.title })) :
    kind === "ogcapi" ? (caps?.collections ?? []).map((c) => ({ id: c.id, title: c.title })) : [];
  return (
    <section className="service-connect" aria-label="Connect a service" data-testid="service-connect">
      <h3>Connect a service</h3>
      {transport.offline && <p className="warning">Working offline: services are not available.</p>}
      <label className="field">
        Type
        <select value={kind} onChange={(e) => { setKind(e.target.value as ServiceKind); setCaps(null); setMessage(null); }} aria-label="Service type">
          {SERVICE_KINDS.map((k) => (
            <option key={k.kind} value={k.kind}>
              {k.label}
            </option>
          ))}
        </select>
      </label>
      <label className="field">
        Address
        <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder={SERVICE_KINDS.find((k) => k.kind === kind)?.hint} aria-label="Service address" />
      </label>
      <div className="catalog-actions">
        <button data-tip="List the service's layers" type="button" className="btn" disabled={busy || !url.trim() || transport.offline} onClick={connect} data-testid="service-connect-btn">
          Connect
        </button>
      </div>
      {caps && (
        <div className="service-choice">
          {options.length > 0 && (
            <label className="field">
              {kind === "wms" ? "Layer" : kind === "wfs" ? "Feature type" : "Collection"}
              <select value={choice} onChange={(e) => setChoice(e.target.value)} aria-label="Service layer">
                {options.map((o) => (
                  <option key={o.id} value={o.id}>
                    {o.title} ({o.id})
                  </option>
                ))}
              </select>
            </label>
          )}
          {kind === "rest" && caps.mapping && (
            <p className="muted">
              {caps.items} records at “{caps.mapping.itemsPath || "(document)"}” · position from {caps.mapping.lonField ?? "?"} / {caps.mapping.latField ?? "?"}
            </p>
          )}
          {kind === "stac" && (
            <label className="field">
              Date or range (RFC 3339, optional)
              <input value={date} onChange={(e) => setDate(e.target.value)} placeholder="2025-01-01T00:00:00Z/2025-12-31T23:59:59Z" aria-label="STAC date range" />
            </label>
          )}
          <label className="field">
            Layer name
            <input value={name} onChange={(e) => setName(e.target.value)} aria-label="New layer name" />
          </label>
          <div className="catalog-actions">
            <button data-tip={["wfs", "ogcapi", "rest", "stac"].includes(kind) ? "Save a copy of the service data" : "Add the live service to the map"} type="button" className="btn primary" disabled={busy} onClick={add} data-testid="service-add">
              {["wfs", "ogcapi", "rest", "stac"].includes(kind) ? "Download snapshot" : "Add to map"}
            </button>
          </div>
        </div>
      )}
      {message && (
        <p className="service-message" role="status" data-testid="service-message">
          {message}
        </p>
      )}
      <GuideLink id="services" />
    </section>
  );
}

export function AddDataPanel({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const [pending, setPending] = useState<Pending | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [url, setUrl] = useState("");
  const [drag, setDrag] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const data = transport.data;
  if (!data || readOnly) {
    return (
      <section className="panel" aria-label="Add data">
        <PanelHead ws={ws} title="Add data" />
        <p className="muted">Adding data needs an editable project.</p>
      </section>
    );
  }
  const probeFiles = async (files: File[]) => {
    if (!files.length) return;
    setBusy(true);
    setError(null);
    setPending(null);
    try {
      const r = await data.upload(files);
      setPending({ uploadId: r.uploadId, report: r.report, choices: initialChoices(r.report) });
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const probeUrl = async () => {
    setBusy(true);
    setError(null);
    setPending(null);
    try {
      const r = await data.probeUrl(projectId, url.trim());
      setPending({ uploadId: "", url: url.trim(), report: r.report, choices: initialChoices(r.report) });
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="panel add-data" aria-label="Add data">
      <PanelHead ws={ws} title="Add data" />
      {!pending && (
        <>
          <div
            className={`dropzone ${drag ? "over" : ""}`}
            data-testid="dropzone"
            onDragOver={(e) => {
              e.preventDefault();
              setDrag(true);
            }}
            onDragLeave={() => setDrag(false)}
            onDrop={(e) => {
              e.preventDefault();
              setDrag(false);
              void probeFiles([...e.dataTransfer.files]);
            }}
          >
            <p>
              Drop files here: GeoJSON, GeoPackage, Shapefile (all parts or a .zip), KML/KMZ, CSV/Excel, GeoTIFF/COG, JPEG2000, GeoParquet.
            </p>
            <button data-tip="Pick files from this device" type="button" className="btn primary" disabled={busy} onClick={() => input.current?.click()}>
              {busy ? "Reading…" : "Choose files"}
            </button>
            <input ref={input} type="file" multiple hidden data-testid="file-input" onChange={(e) => void probeFiles([...(e.target.files ?? [])])} />
          </div>
          <div className="url-import">
            <label className="field">
              Or a web address (COG, GeoJSON…)
              <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://…/image.tif" aria-label="Data address" />
            </label>
            <button data-tip="Read the file at this link" type="button" className="btn" disabled={busy || !url.trim() || transport.offline} onClick={probeUrl}>
              Read
            </button>
          </div>
          {error && (
            <p className="import-result error" role="alert" data-testid="probe-error">
              {error}
            </p>
          )}
          <div className="guide-row">
            <GuideLink id="add-files" />
            <GuideLink id="add-link" />
          </div>
          <ServiceConnect ws={ws} />
          <WeatherImport ws={ws} />
        </>
      )}
      {pending && <ImportReview ws={ws} pending={pending} onDone={() => setPending(null)} />}
    </section>
  );
}

export { upsertDataset };
