/**
 * Imagery and time UI: imagery search (STAC, online and over saved records), adding scene assets,
 * georeferencing a scan, the time bar, raster identify, raster display styles, charts with
 * gaps and weather imports.
 */
import type { MapLayer, TimeSlider } from "@solvor/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import { type DatasetRecord, type Gcp, type GeorefFit, type StacFootprint, type TimeInfo, errorText, stacAssets } from "../data";
import { findNode, updateNode } from "../project";
import { type Workspace, useWs } from "../store";
import { PRODUCT_LABEL, frameLabel, frames, rangeOf } from "../time";
import { addUserLayer, upsertDataset } from "../userdata";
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

const STAC_APIS: Array<[string, string]> = [
  ["https://stac.dataspace.copernicus.eu/v1", "Copernicus Data Space (CDSE)"],
  ["https://earth-search.aws.element84.com/v1", "Earth Search (AWS, public COGs)"],
];

const COLLECTIONS: Record<string, string> = {
  "https://stac.dataspace.copernicus.eu/v1": "sentinel-2-l2a",
  "https://earth-search.aws.element84.com/v1": "sentinel-2-c1-l2a",
};

const DEFAULT_API = "https://stac.dataspace.copernicus.eu/v1";

const fmtDate = (s?: string) => (s ? s.replace("T", " ").replace("Z", " UTC") : "—");

/** One result row: acquisition details, sensor and asset links. */
function SceneRow({ f, onAdd, busy }: { f: StacFootprint; onAdd?: (href: string, key: string) => void; busy: boolean }) {
  const p = f.properties;
  const assets = stacAssets(f);
  const rasters = assets.filter((a) => /tiff|jp2|cog/i.test(a.type ?? "") || /\.(tif|tiff|jp2)(\?|$)/i.test(a.href));
  return (
    <li className="job-item" data-testid="stac-item" data-item={p.item_id}>
      <div>
        <strong>{p.item_id}</strong>
      </div>
      <dl className="kv compact">
        <div><dt>Acquired</dt><dd data-testid="stac-datetime">{fmtDate(p.datetime)}</dd></div>
        <div><dt>Sensor</dt><dd>{[p.platform ?? p.constellation, p.instruments].filter(Boolean).join(" · ") || "—"}</dd></div>
        <div><dt>Cloud</dt><dd data-testid="stac-cloud">{typeof p.cloud_cover === "number" ? `${p.cloud_cover.toFixed(1)} %` : "unknown"}</dd></div>
        {p.processing_level && <div><dt>Level</dt><dd>{p.processing_level}</dd></div>}
        {p.tile && <div><dt>Tile</dt><dd>{p.tile}</dd></div>}
        {p.gsd !== undefined && p.gsd !== null && <div><dt>GSD</dt><dd>{p.gsd} m</dd></div>}
      </dl>
      <details>
        <summary>{assets.length} assets</summary>
        <ul className="asset-list">
          {assets.map((a) => (
            <li key={a.key}>
              <a href={a.account ? undefined : a.href} target="_blank" rel="noreferrer" title={a.href}>
                {a.key}
              </a>{" "}
              <span className="muted">{a.title ?? a.type ?? ""}</span>
              {a.account && <span className="badge" title="Reading this asset needs an account with the provider">account needed</span>}
            </li>
          ))}
        </ul>
      </details>
      {onAdd && rasters.length > 0 && (
        <div className="catalog-actions">
          {rasters.slice(0, 6).map((a) => (
            <button key={a.key} type="button" className="btn" disabled={busy || a.account} data-testid="stac-add" data-asset={a.key} title={a.account ? "Needs an account with the provider" : `Add ${a.key}, clipped to the map view`} onClick={() => onAdd(a.href, a.key)}>
              Add {a.key}
            </button>
          ))}
        </div>
      )}
    </li>
  );
}

/** EO-01: search by area, date and cloud; acquisition details; add an asset; offline lookup. */
export function ImageryPanel({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const datasets = useWs(ws, (s) => s.datasets);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const data = transport.data;
  const [url, setUrl] = useState(DEFAULT_API);
  const [collection, setCollection] = useState(COLLECTIONS[DEFAULT_API] ?? "");
  const [from, setFrom] = useState("2025-06-01");
  const [to, setTo] = useState("2025-09-30");
  const [maxCloud, setMaxCloud] = useState("20");
  const [results, setResults] = useState<StacFootprint[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const saved = Object.values(datasets).filter((d) => d.fields.some((f) => f.name === "item_id"));
  const [savedId, setSavedId] = useState("");
  const [offline, setOffline] = useState<StacFootprint[] | null>(null);

  if (!data) return null;
  const interval = () => `${from ? `${from}T00:00:00Z` : ".."}/${to ? `${to}T23:59:59Z` : ".."}`;
  const query = () => ({
    bbox: ws.getState().mapApi?.bounds(),
    datetime: interval(),
    collections: collection.trim() ? [collection.trim()] : [],
    maxCloud: maxCloud.trim() ? Number(maxCloud) : undefined,
    maxItems: 200,
  });
  const act = async (fn: () => Promise<void>) => {
    setBusy(true);
    setMsg(null);
    try {
      await fn();
    } catch (e) {
      setMsg(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const search = () =>
    act(async () => {
      const r = await data.stacSearch(url, query());
      setResults(r.footprints ?? []);
      setMsg(`${r.footprints?.length ?? 0} scene(s) in ${r.pages ?? 1} page(s).`);
    });
  const add = (f: StacFootprint, href: string, key: string) =>
    act(async () => {
      const eo = data.eo;
      if (!eo) throw new Error("adding imagery is not available here");
      const r = await eo.materialize(projectId, { href, item: f.properties as unknown as Record<string, unknown>, asset: key, aoi: ws.getState().mapApi?.bounds() });
      addUserLayer(ws, r.dataset);
      setMsg(`Added ${r.dataset.name} (${r.dataset.raster?.width} × ${r.dataset.raster?.height}).`);
    });
  const save = () =>
    act(async () => {
      const r = await data.addService(projectId, { kind: "stac", url, query: query(), name: `Imagery search ${from}–${to}` });
      if (r.dataset) {
        upsertDataset(ws, r.dataset);
        setSavedId(r.dataset.id);
        setMsg(`Saved ${r.dataset.featureCount} records for offline lookup.`);
      }
    });
  const lookup = () =>
    act(async () => {
      const eo = data.eo;
      if (!eo) throw new Error("not available here");
      const r = await eo.offline(projectId, { datasetId: savedId || saved[0]?.id || "", bbox: ws.getState().mapApi?.bounds(), datetime: interval(), maxCloud: maxCloud.trim() ? Number(maxCloud) : undefined });
      setOffline(r.features);
      setMsg(`${r.matched} saved record(s) match (no network used).`);
    });

  return (
    <section className="panel imagery-panel" aria-label="Imagery" data-testid="imagery-panel">
      <PanelHead ws={ws} title="Imagery" />
      <GuideLink id="imagery" />
      <form className="analysis-form" onSubmit={(e) => { e.preventDefault(); void search(); }}>
        <label className="field">
          STAC API
          <input list="stac-apis" value={url} aria-label="STAC API" onChange={(e) => { setUrl(e.target.value); if (COLLECTIONS[e.target.value]) setCollection(COLLECTIONS[e.target.value] ?? ""); }} />
          <datalist id="stac-apis">
            {STAC_APIS.map(([u, l]) => (
              <option key={u} value={u}>{l}</option>
            ))}
          </datalist>
        </label>
        <label className="field">
          Collection
          <input value={collection} aria-label="Collection" onChange={(e) => setCollection(e.target.value)} />
        </label>
        <div className="mapping">
          <label className="field">From<input type="date" value={from} aria-label="From" onChange={(e) => setFrom(e.target.value)} /></label>
          <label className="field">Until<input type="date" value={to} aria-label="Until" onChange={(e) => setTo(e.target.value)} /></label>
        </div>
        <label className="field">
          Max cloud cover (%)
          <input type="number" min={0} max={100} value={maxCloud} aria-label="Max cloud cover" onChange={(e) => setMaxCloud(e.target.value)} />
        </label>
        <p className="muted">Area: the current map view. Dates are UTC.</p>
        <div className="catalog-actions">
          <button data-tip="Search for images" type="submit" className="btn primary" disabled={busy || transport.offline} data-testid="stac-search">Search</button>
          <button data-tip="Keep results for offline search" type="button" className="btn" disabled={busy || readOnly || transport.offline} data-testid="stac-save" onClick={() => void save()}>Save results for offline</button>
        </div>
      </form>
      {msg && <p className="service-message" role="status" data-testid="imagery-message">{msg}</p>}
      {results && (
        <ul className="job-list" aria-label="Scenes" data-testid="stac-results">
          {results.length === 0 && <li className="muted">No scenes match. Widen the dates or the cloud limit.</li>}
          {results.map((f) => (
            <SceneRow key={f.id} f={f} busy={busy || readOnly} onAdd={(href, key) => void add(f, href, key)} />
          ))}
        </ul>
      )}
      <h3>Saved searches (offline)</h3>
      {saved.length === 0 ? (
        <p className="muted">Save a search to look it up later without a network.</p>
      ) : (
        <>
          <label className="field">
            Saved search
            <select value={savedId || saved[0]?.id} aria-label="Saved search" onChange={(e) => setSavedId(e.target.value)}>
              {saved.map((d) => (
                <option key={d.id} value={d.id}>{d.name} ({d.featureCount})</option>
              ))}
            </select>
          </label>
          <button data-tip="Search saved results offline" type="button" className="btn" disabled={busy} data-testid="stac-offline-search" onClick={() => void lookup()}>Search saved records</button>
          {offline && (
            <ul className="job-list" aria-label="Saved scenes" data-testid="stac-offline-results">
              {offline.map((f) => (
                <SceneRow key={f.id} f={f} busy />
              ))}
            </ul>
          )}
        </>
      )}
    </section>
  );
}

// ------------------------------------------------------------------ georeferencing

/** EO-04: control points from the scan (pixel) and the map, model fit with residuals, warp. */
export function GeorefPanel({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const datasets = useWs(ws, (s) => s.datasets);
  const eo = transport.data?.eo;
  const api = transport.data?.jobs;
  const rasters = Object.values(datasets).filter((d) => d.kind === "raster");
  const [id, setId] = useState("");
  const rec = datasets[id] ?? rasters[0];
  const [gcps, setGcps] = useState<Gcp[]>([]);
  const [crs, setCrs] = useState("EPSG:4326");
  const [order, setOrder] = useState(1);
  const [fit, setFit] = useState<GeorefFit | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [scale, setScale] = useState(1);
  const img = useRef<HTMLImageElement>(null);

  if (!eo || !api) return null;
  const src = rec ? eo.pixelsUrl(projectId, rec.id, 800) : "";
  const onImg = async () => {
    try {
      const r = await fetch(src, { credentials: "same-origin" });
      const s = Number(r.headers.get("x-solvor-scale") ?? "1");
      if (s > 0) setScale(s);
    } catch {
      setScale(1);
    }
  };
  const clickImage = (e: React.MouseEvent<HTMLImageElement>) => {
    const el = img.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    const px = ((e.clientX - r.left) / r.width) * el.naturalWidth * scale;
    const ln = ((e.clientY - r.top) / r.height) * el.naturalHeight * scale;
    const n: Gcp = { id: String(gcps.length + 1), pixel: Math.round(px * 10) / 10, line: Math.round(ln * 10) / 10, x: NaN, y: NaN };
    setGcps([...gcps, n]);
    setMsg(`Point ${n.id} at pixel ${n.pixel}, line ${n.line}: now click its position on the map (or type it).`);
    ws.setState({
      pick: (p) => {
        setGcps((g) => g.map((x) => (x.id === n.id ? { ...x, x: Number(p[0].toFixed(6)), y: Number(p[1].toFixed(6)) } : x)));
        setCrs("EPSG:4326");
        setMsg(`Point ${n.id} placed.`);
      },
    });
  };
  const complete = gcps.filter((g) => [g.pixel, g.line, g.x, g.y].every((v) => Number.isFinite(v)));
  const doFit = async () => {
    setMsg(null);
    try {
      const f = await eo.georefFit(complete, crs, order);
      setFit(f);
    } catch (e) {
      setFit(null);
      setMsg(errorText(e));
    }
  };
  const warp = async (preview: boolean) => {
    if (!rec) return;
    try {
      const r = await api.submit(projectId, {
        name: preview ? "Georeference preview" : "Georeference",
        steps: [{ spec: { tool: "georeference", input: { kind: "dataset", id: rec.id }, gcps: complete, gcpCrs: crs, order, ...(preview ? { maxSize: 512 } : {}), options: { outputName: `${rec.name} (${preview ? "preview" : "georeferenced"})` } } }],
      });
      ws.setState({ trackedJobs: [...ws.getState().trackedJobs, ...r.jobs.map((j) => j.id)] });
      setMsg(preview ? "Preview started; it is added to the map when ready." : "Georeferencing started.");
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  const set = (i: number, k: keyof Gcp, v: string) => setGcps(gcps.map((g, n) => (n === i ? { ...g, [k]: Number(v) } : g)));

  return (
    <section className="panel georef-panel" aria-label="Georeference" data-testid="georef-panel">
      <PanelHead ws={ws} title="Georeference" />
      <GuideLink id="georef" />
      <label className="field">
        Scan
        <select value={rec?.id ?? ""} aria-label="Scan" onChange={(e) => { setId(e.target.value); setGcps([]); setFit(null); }}>
          {rasters.map((d) => (
            <option key={d.id} value={d.id}>{d.name}</option>
          ))}
        </select>
      </label>
      {rec && (
        <img ref={img} src={src} alt={`${rec.name} in pixel space: click a control point`} className="georef-image" data-testid="georef-image" onLoad={() => void onImg()} onClick={clickImage} />
      )}
      <table className="gcp-table" data-testid="gcp-table">
        <thead>
          <tr><th>#</th><th>Pixel</th><th>Line</th><th>X</th><th>Y</th><th>Residual</th><th /></tr>
        </thead>
        <tbody>
          {gcps.map((g, i) => {
            const r = fit?.residuals.find((x) => x.id === g.id);
            return (
              <tr key={i}>
                <td>{g.id}</td>
                {(["pixel", "line", "x", "y"] as const).map((k) => (
                  <td key={k}><input aria-label={`Point ${g.id} ${k}`} value={Number.isFinite(g[k]) ? String(g[k]) : ""} onChange={(e) => set(i, k, e.target.value)} /></td>
                ))}
                <td>{r ? `${r.errorM.toFixed(2)} m` : ""}</td>
                <td><button type="button" className="icon-btn" aria-label={`Remove point ${g.id}`} onClick={() => setGcps(gcps.filter((_, n) => n !== i))}>×</button></td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <button data-tip="Type coordinates for a point" type="button" className="link-btn" onClick={() => setGcps([...gcps, { id: String(gcps.length + 1), pixel: NaN, line: NaN, x: NaN, y: NaN }])}>Add a point by typing</button>
      <div className="mapping">
        <label className="field">Point CRS<input value={crs} aria-label="Point CRS" onChange={(e) => setCrs(e.target.value)} /></label>
        <label className="field">
          Model
          <select value={order} aria-label="Model" onChange={(e) => setOrder(Number(e.target.value))}>
            <option value={1}>Affine (3+ points)</option>
            <option value={2} disabled={complete.length < 6}>Polynomial 2 (6+ points)</option>
            <option value={3} disabled={complete.length < 10}>Polynomial 3 (10+ points)</option>
          </select>
        </label>
      </div>
      <div className="catalog-actions">
        <button data-tip="Fit the points to the map" type="button" className="btn primary" data-testid="georef-fit" onClick={() => void doFit()}>Fit ({complete.length} points)</button>
        <button data-tip="Show the fitted image" type="button" className="btn" disabled={!fit} onClick={() => void warp(true)}>Preview</button>
        <button data-tip="Save the georeferenced image" type="button" className="btn" disabled={!fit} data-testid="georef-run" onClick={() => void warp(false)}>Georeference</button>
      </div>
      {fit && (
        <div className="service-message" data-testid="georef-result">
          RMSE {fit.rmseM.toFixed(2)} m ({fit.rmsePx.toFixed(2)} px) over {fit.points} points, {fit.redundancy} redundant
          {fit.looRmseM !== null ? ` · leave-one-out ${fit.looRmseM.toFixed(2)} m` : ""} · condition {fit.condition.toExponential(1)}
          {fit.warnings.map((w) => (
            <div key={w} className="warn">{w}</div>
          ))}
        </div>
      )}
      {msg && <p className="service-message" role="status" data-testid="georef-message">{msg}</p>}
    </section>
  );
}

// ------------------------------------------------------------------ time bar

const STEPS: Array<[TimeSlider["step"], string]> = [["hour", "Hour"], ["day", "Day"], ["week", "Week"], ["month", "Month"], ["year", "Year"]];

/** TIME-01: range, step, scrub and play; layers without data in the frame are listed as gaps. */
export function TimeBar({ ws }: { ws: Workspace }) {
  const doc = useWs(ws, (s) => s.doc);
  const datasets = useWs(ws, (s) => s.datasets);
  const gaps = useWs(ws, (s) => s.timeGaps);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const [playing, setPlaying] = useState(false);
  const timed = useMemo(() => {
    const ids = new Set<string>();
    const walk = (ns: typeof doc.layerTree) => {
      for (const n of ns) {
        if (n.kind === "layer" && n.source.userDatasetId) ids.add(n.source.userDatasetId);
        if (n.kind === "group") walk(n.children);
      }
    };
    walk(doc.layerTree);
    return Object.values(datasets).filter((d) => ids.has(d.id) && d.time);
  }, [doc, datasets]);
  const range = rangeOf(timed);
  const t = doc.time;
  const list = t ? frames(t.start, t.end, t.step) : [];
  const idx = Math.min(t?.frame ?? 0, Math.max(0, list.length - 1));
  const setT = (next: Partial<TimeSlider>) =>
    ws.getState().update((d) => {
      const base: TimeSlider = d.time ?? { start: range?.start ?? "", end: range?.end ?? "", step: "day", frame: 0, enabled: true };
      return { ...d, time: { ...base, ...next } };
    });
  useEffect(() => {
    if (!playing || !t) return;
    const h = setInterval(() => {
      const cur = ws.getState().doc.time;
      if (!cur) return;
      const n = frames(cur.start, cur.end, cur.step).length;
      const f = ((cur.frame ?? 0) + 1) % Math.max(1, n);
      ws.getState().update((d) => ({ ...d, time: { ...cur, frame: f } }));
    }, 1200);
    return () => clearInterval(h);
  }, [playing, t, ws]);
  if (!range && !t) return null;
  const frame = list[idx];
  const products = [...new Set(timed.map((d) => d.time?.product).filter(Boolean))] as Array<TimeInfo["product"]>;
  return (
    <div className="time-bar" data-testid="time-bar" role="group" aria-label="Time">
      <label className="check">
        <input type="checkbox" checked={Boolean(t?.enabled)} disabled={readOnly} aria-label="Time slider" onChange={(e) => (t ? setT({ enabled: e.target.checked }) : setT({ enabled: true }))} />
        Time
      </label>
      {t?.enabled && (
        <>
          <select value={t.step} aria-label="Step" onChange={(e) => setT({ step: e.target.value as TimeSlider["step"], frame: 0 })}>
            {STEPS.map(([v, l]) => (
              <option key={v} value={v}>{l}</option>
            ))}
          </select>
          <button type="button" className="icon-btn" aria-label="Previous frame" onClick={() => setT({ frame: Math.max(0, idx - 1) })}>‹</button>
          <input type="range" min={0} max={Math.max(0, list.length - 1)} value={idx} aria-label="Frame" aria-valuetext={frame ? frameLabel(frame, t.step) : ""} onChange={(e) => setT({ frame: Number(e.target.value) })} />
          <button type="button" className="icon-btn" aria-label="Next frame" onClick={() => setT({ frame: Math.min(list.length - 1, idx + 1) })}>›</button>
          <button type="button" className="btn" aria-label={playing ? "Pause" : "Play"} data-testid="time-play" onClick={() => setPlaying(!playing)}>{playing ? "Pause" : "Play"}</button>
          <span className="time-frame" data-testid="time-frame" data-start={frame?.start} data-end={frame?.end}>
            {frame ? frameLabel(frame, t.step) : "—"} · {idx + 1}/{list.length}
          </span>
          {products.length > 0 && <span className="muted">{products.map((p) => PRODUCT_LABEL[p]).join(" · ")}</span>}
          {gaps.length > 0 && (
            <span className="time-gaps" data-testid="time-gaps" title="These layers have no data in this frame">
              No data in this frame: {gaps.join(", ")}
            </span>
          )}
        </>
      )}
    </div>
  );
}

// ------------------------------------------------------------------ raster identify

export function RasterPopup({ ws }: { ws: Workspace }) {
  const rv = useWs(ws, (s) => s.rasterValues);
  if (!rv) return null;
  return (
    <div className="feature-popup raster-popup" role="dialog" aria-label={`${rv.layerName} pixel values`} data-testid="raster-popup">
      <div className="feature-popup-head">
        <div>
          <div className="eyebrow">{rv.layerName}</div>
          <strong>Pixel {rv.values.pixel?.join(", ")}</strong>
        </div>
        <button data-tip="Close" type="button" className="icon-btn" aria-label="Close" onClick={() => ws.setState({ rasterValues: null })}>×</button>
      </div>
      <dl className="kv">
        {(rv.values.bands ?? []).map((b) => (
          <div key={b.band}>
            <dt>{b.name || `Band ${b.band}`}</dt>
            <dd data-testid="raster-value" data-band={b.band}>
              {b.nodata ? "NoData" : `${Number(b.value).toLocaleString(undefined, { maximumFractionDigits: 6 })}${b.unit ? ` ${b.unit}` : ""}`}
              {!b.nodata && b.stored !== b.value ? <span className="muted"> (stored {b.stored})</span> : null}
            </dd>
          </div>
        ))}
      </dl>
      {rv.values.time?.start && <p className="muted">{PRODUCT_LABEL[rv.values.time.product]} · {fmtDate(rv.values.time.start)}</p>}
    </div>
  );
}

// ------------------------------------------------------------------ raster display style

const RAMPS = ["gray", "viridis", "ndvi", "rdbu", "thermal"] as const;

function bandIndex(rec: DatasetRecord, name: string): number | undefined {
  const i = (rec.raster?.bandNames ?? []).findIndex((b) => b.toUpperCase().replace(/_\d+M$/, "") === name);
  return i >= 0 ? i + 1 : undefined;
}

/** EO-02: band choice and order (true / false colour), contrast and ramps; display only. */
export function RasterStyleEditor({ ws, layer, rec }: { ws: Workspace; layer: MapLayer; rec: DatasetRecord }) {
  const r = rec.raster;
  if (!r) return null;
  const st = layer.style ?? {};
  const bands = st.bands ?? (r.bands >= 3 ? [1, 2, 3] : [1]);
  const n = r.bands;
  const names = (i: number) => r.bandNames?.[i - 1] || `Band ${i}`;
  const stretchOf = (k: number): [number, number] => {
    const s = (st.stretch as Array<[number, number]> | undefined)?.[k];
    if (s) return s;
    const b = bands[k] ?? 1;
    return (r.percentiles?.[b - 1] ?? r.stats[b - 1] ?? [0, 255]) as [number, number];
  };
  const save = (next: Partial<NonNullable<MapLayer["style"]>>) =>
    ws.getState().setTree((t) => updateNode(t, layer.id, { style: { ...(layer.style ?? {}), ...next } }));
  const presets: Array<[string, number[] | null]> = [
    ["True colour (red, green, blue)", [bandIndex(rec, "B04") ?? bandIndex(rec, "SR_B4") ?? 3, bandIndex(rec, "B03") ?? 2, bandIndex(rec, "B02") ?? 1]],
    ["False colour (NIR, red, green)", [bandIndex(rec, "B08") ?? bandIndex(rec, "SR_B5") ?? 4, bandIndex(rec, "B04") ?? bandIndex(rec, "SR_B4") ?? 3, bandIndex(rec, "B03") ?? 2]],
  ];
  return (
    <fieldset className="raster-style" data-testid="raster-style">
      <legend>Display</legend>
      {n >= 3 && (
        <label className="field">
          Preset
          <select aria-label="Band preset" value="" onChange={(e) => { const p = presets[Number(e.target.value)]; if (p?.[1]) save({ bands: p[1] as [number, number, number], stretch: undefined, colormap: undefined }); }}>
            <option value="">Choose…</option>
            {presets.map(([l, b], i) => (
              <option key={l} value={i} disabled={!b || b.some((x) => x > n)}>{l}</option>
            ))}
          </select>
        </label>
      )}
      <label className="field">
        Bands shown
        <select aria-label="Bands shown" value={bands.length === 3 ? "rgb" : "one"} onChange={(e) => save({ bands: (e.target.value === "rgb" ? [1, 2, Math.min(3, n)] : [bands[0] ?? 1]) as [number] | [number, number, number], stretch: undefined })}>
          <option value="one">One band</option>
          <option value="rgb" disabled={n < 3}>Three bands (RGB)</option>
        </select>
      </label>
      {bands.map((b, k) => {
        const [lo, hi] = stretchOf(k);
        return (
          <div key={k} className="mapping">
            <select aria-label={bands.length === 3 ? `${["Red", "Green", "Blue"][k]} band` : "Band"} value={b} onChange={(e) => save({ bands: bands.map((x, j) => (j === k ? Number(e.target.value) : x)) as [number] })}>
              {Array.from({ length: n }, (_, i) => i + 1).map((i) => (
                <option key={i} value={i}>{names(i)}</option>
              ))}
            </select>
            <input type="number" step="any" aria-label={`Stretch minimum ${k + 1}`} value={lo} onChange={(e) => save({ stretch: bands.map((_, j) => (j === k ? [Number(e.target.value), hi] : stretchOf(j))) as never })} />
            <input type="number" step="any" aria-label={`Stretch maximum ${k + 1}`} value={hi} onChange={(e) => save({ stretch: bands.map((_, j) => (j === k ? [lo, Number(e.target.value)] : stretchOf(j))) as never })} />
          </div>
        );
      })}
      {bands.length === 1 && (
        <label className="field">
          Colour ramp
          <select aria-label="Colour ramp" value={st.colormap ?? ""} onChange={(e) => save({ colormap: (e.target.value || undefined) as never })}>
            <option value="">Grey</option>
            {RAMPS.filter((x) => x !== "gray").map((x) => (
              <option key={x} value={x}>{x}</option>
            ))}
          </select>
        </label>
      )}
      <button data-tip="Stretch to the 2–98 % values" type="button" className="link-btn" data-testid="raster-auto-stretch" onClick={() => save({ stretch: undefined })}>Auto stretch (2–98 %)</button>
      <p className="muted">Display only: analysis and identify use the stored values.</p>
    </fieldset>
  );
}

/** The raster style editor for a layer id (used by the layers panel). */
export function RasterStyleFor({ ws, layerId }: { ws: Workspace; layerId: string }) {
  const doc = useWs(ws, (s) => s.doc);
  const datasets = useWs(ws, (s) => s.datasets);
  const node = findNode(doc.layerTree, layerId);
  if (!node || node.kind !== "layer" || !node.source.userDatasetId) return null;
  const rec = datasets[node.source.userDatasetId];
  if (!rec || rec.kind !== "raster") return null;
  return <RasterStyleEditor ws={ws} layer={node} rec={rec} />;
}

// ------------------------------------------------------------------ charts

export interface SeriesPoint {
  date: string;
  value: number | null;
  status?: string;
}

/** A line chart over time; a missing value breaks the line and is marked as a gap. */
export function SeriesChart({ points, unit, title }: { points: SeriesPoint[]; unit?: string; title: string }) {
  const W = 320;
  const H = 140;
  const pad = 28;
  const ts = points.map((p) => Date.parse(p.date));
  const vals = points.map((p) => p.value).filter((v): v is number => v !== null && Number.isFinite(v));
  if (points.length === 0) return <p className="muted">No values.</p>;
  const t0 = Math.min(...ts);
  const t1 = Math.max(...ts);
  const v0 = vals.length ? Math.min(...vals) : 0;
  const v1 = vals.length ? Math.max(...vals) : 1;
  const x = (t: number) => pad + ((t - t0) / Math.max(1, t1 - t0)) * (W - 2 * pad);
  const y = (v: number) => H - pad - ((v - v0) / Math.max(1e-12, v1 - v0)) * (H - 2 * pad);
  const segs: string[] = [];
  let cur = "";
  points.forEach((p, i) => {
    if (p.value === null || !Number.isFinite(p.value)) {
      if (cur) segs.push(cur);
      cur = "";
      return;
    }
    cur += `${cur ? "L" : "M"}${x(ts[i] ?? t0).toFixed(1)},${y(p.value).toFixed(1)}`;
  });
  if (cur) segs.push(cur);
  const gaps = points.filter((p) => p.value === null);
  return (
    <figure className="series-chart">
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`${title}: ${vals.length} values, ${gaps.length} gaps`} data-testid="series-chart" data-points={vals.length} data-gaps={gaps.length}>
        <line x1={pad} y1={H - pad} x2={W - pad} y2={H - pad} stroke="currentColor" opacity={0.3} />
        <text x={2} y={pad} fontSize={9}>{v1.toLocaleString(undefined, { maximumFractionDigits: 3 })}</text>
        <text x={2} y={H - pad} fontSize={9}>{v0.toLocaleString(undefined, { maximumFractionDigits: 3 })}</text>
        {segs.map((d, i) => (
          <path key={i} d={d} fill="none" stroke="#1f6feb" strokeWidth={1.5} />
        ))}
        {points.map((p, i) =>
          p.value === null ? (
            <line key={i} x1={x(ts[i] ?? t0)} x2={x(ts[i] ?? t0)} y1={pad} y2={H - pad} stroke="#d1242f" strokeDasharray="2 2" opacity={0.6}>
              <title>{`${p.date.slice(0, 10)}: no value (${p.status ?? "gap"})`}</title>
            </line>
          ) : (
            <circle key={i} cx={x(ts[i] ?? t0)} cy={y(p.value)} r={2.5} fill="#1f6feb">
              <title>{`${p.date.slice(0, 16).replace("T", " ")}: ${p.value}${unit ? ` ${unit}` : ""}`}</title>
            </circle>
          ),
        )}
        <text x={pad} y={H - 8} fontSize={9}>{new Date(t0).toISOString().slice(0, 10)}</text>
        <text x={W - pad} y={H - 8} fontSize={9} textAnchor="end">{new Date(t1).toISOString().slice(0, 10)}</text>
      </svg>
      <figcaption className="muted">{title}{unit ? ` (${unit})` : ""}{gaps.length ? ` · ${gaps.length} gap(s) shown as dashed lines` : ""}</figcaption>
    </figure>
  );
}

/** A chart of an observation dataset: one element (and station) over time; failed QC excluded. */
export function ObservationChart({ ws, rec }: { ws: Workspace; rec: DatasetRecord }) {
  const data = ws.getState().transport.data;
  const projectId = ws.getState().projectId;
  const [element, setElement] = useState("");
  const [elements, setElements] = useState<string[]>([]);
  const [pts, setPts] = useState<SeriesPoint[]>([]);
  const [unit, setUnit] = useState("");
  const [includeFailed, setIncludeFailed] = useState(false);
  const field = rec.time?.field ?? "time";
  useEffect(() => {
    if (!data) return;
    void data.table(projectId, rec.id, { limit: 2000, sort: field }).then((p) => {
      const els = [...new Set(p.rows.map((r) => String(r.properties.element ?? "")))].filter(Boolean);
      setElements(els);
      if (!element && els[0]) setElement(els[0]);
    });
  }, [data, projectId, rec.id, field, element]);
  useEffect(() => {
    if (!data || !element) return;
    const filter = `"element" = '${element.replace(/'/g, "''")}'${includeFailed ? "" : ` AND "qc_ok" = 1`}`;
    void data.table(projectId, rec.id, { filter, sort: field, limit: 5000 }).then((p) => {
      setUnit(String(p.rows[0]?.properties.unit ?? ""));
      // A missing day between two observations is shown as a gap.
      const rows = p.rows.map((r) => ({ date: String(r.properties[field]), value: Number(r.properties.value) }));
      const out: SeriesPoint[] = [];
      rows.forEach((r, i) => {
        const prev = rows[i - 1];
        if (prev && Date.parse(r.date) - Date.parse(prev.date) > 1.5 * 86_400_000 && rec.time?.product === "observation") {
          out.push({ date: new Date(Date.parse(prev.date) + 86_400_000).toISOString(), value: null, status: "missing" });
        }
        out.push(r);
      });
      setPts(out);
    });
  }, [data, projectId, rec.id, element, field, includeFailed, rec.time?.product]);
  if (elements.length === 0) return null;
  return (
    <div className="observation-chart" data-testid="observation-chart">
      <div className="mapping">
        <select aria-label="Element" value={element} onChange={(e) => setElement(e.target.value)}>
          {elements.map((e) => (
            <option key={e} value={e}>{e}</option>
          ))}
        </select>
        <label className="check">
          <input type="checkbox" checked={includeFailed} onChange={(e) => setIncludeFailed(e.target.checked)} />
          Include values that failed quality checks
        </label>
      </div>
      <SeriesChart points={pts} unit={unit} title={`${element} · ${rec.time ? PRODUCT_LABEL[rec.time.product] : ""}`} />
    </div>
  );
}

/** Time details of a dataset, with a manual date for rasters that have none. */
export function TimeDetails({ ws, rec }: { ws: Workspace; rec: DatasetRecord }) {
  const eo = ws.getState().transport.data?.eo;
  const readOnly = ws.getState().readOnly;
  const [date, setDate] = useState("");
  const [msg, setMsg] = useState<string | null>(null);
  const t = rec.time;
  const setTime = async () => {
    if (!eo) return;
    try {
      const d = date.length === 10 ? `${date}T00:00:00Z` : date;
      const end = date.length === 10 ? new Date(Date.parse(d) + 86_400_000).toISOString().replace(/\.\d{3}Z$/, "Z") : undefined;
      const r = await eo.setTime(ws.getState().projectId, rec.id, { start: d, end, product: rec.kind === "raster" ? "imagery" : "observation", label: "date set by hand" });
      upsertDataset(ws, r);
      setMsg("Date saved.");
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  return (
    <div className="time-details">
      {t ? (
        <dl className="kv">
          <div><dt>Product</dt><dd data-testid="time-label" data-product={t.product}>{PRODUCT_LABEL[t.product]}</dd></div>
          {t.label && <div><dt>About</dt><dd>{t.label}</dd></div>}
          {t.start && <div><dt>{t.end ? "From" : "At"}</dt><dd>{fmtDate(t.start)}</dd></div>}
          {t.end && <div><dt>Until</dt><dd>{fmtDate(t.end)} (exclusive)</dd></div>}
          {t.field && <div><dt>Row time</dt><dd>{t.field}{t.endField ? ` → ${t.endField}` : ""}</dd></div>}
          {t.issued && <div><dt>Issued</dt><dd>{fmtDate(t.issued)}</dd></div>}
        </dl>
      ) : (
        <p className="muted">No time recorded.</p>
      )}
      {!readOnly && eo && !t?.field && (
        <div className="mapping">
          <input type="date" aria-label="Date (UTC)" value={date} onChange={(e) => setDate(e.target.value)} />
          <button data-tip="Set the image date" type="button" className="btn" disabled={!date} onClick={() => void setTime()}>Set date</button>
        </div>
      )}
      {msg && <p className="muted" role="status">{msg}</p>}
    </div>
  );
}

// ------------------------------------------------------------------ weather

/** TIME-02: NOAA station observations (file or NCEI), forecasts and reanalysis, labelled. */
export function WeatherImport({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const data = transport.data;
  const [file, setFile] = useState<File | null>(null);
  const [station, setStation] = useState({ id: "", name: "", lon: "", lat: "" });
  const [ncei, setNcei] = useState({ url: "https://www.ncei.noaa.gov/access/services/data/v1", stations: "NLM00006260", start: "2025-06-01", end: "2025-06-30", elements: "TMAX,TMIN,PRCP" });
  const [om, setOm] = useState({ product: "forecast", url: "https://api.open-meteo.com/v1/forecast", start: "2025-06-01", end: "2025-06-07", days: "7" });
  const [msg, setMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  if (!data) return null;
  const act = async (fn: () => Promise<DatasetRecord | undefined>) => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await fn();
      if (r) {
        addUserLayer(ws, r);
        setMsg(`Added ${r.name}: ${r.featureCount.toLocaleString()} rows · ${r.time ? PRODUCT_LABEL[r.time.product] : ""}.`);
      }
    } catch (e) {
      setMsg(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const centre = () => {
    const b = ws.getState().mapApi?.bounds();
    return b ? { lon: (b[0] + b[2]) / 2, lat: (b[1] + b[3]) / 2 } : { lon: 0, lat: 0 };
  };
  return (
    <section className="weather" data-testid="weather" aria-label="Weather and climate">
      <h3>Weather stations (NOAA GHCN-Daily file)</h3>
      <GuideLink id="weather" />
      <input type="file" accept=".csv,.gz,.dly" aria-label="GHCN-Daily file" onChange={(e) => setFile(e.target.files?.[0] ?? null)} />
      <div className="mapping">
        <input placeholder="Station id" aria-label="Station id" value={station.id} onChange={(e) => setStation({ ...station, id: e.target.value })} />
        <input placeholder="Name" aria-label="Station name" value={station.name} onChange={(e) => setStation({ ...station, name: e.target.value })} />
      </div>
      <div className="mapping">
        <input placeholder="Longitude" aria-label="Station longitude" value={station.lon} onChange={(e) => setStation({ ...station, lon: e.target.value })} />
        <input placeholder="Latitude" aria-label="Station latitude" value={station.lat} onChange={(e) => setStation({ ...station, lat: e.target.value })} />
      </div>
      <button data-tip="Import the station file"
        type="button"
        className="btn"
        disabled={busy || !file || !data.eo}
        data-testid="ghcn-import"
        onClick={() =>
          void act(async () => {
            const r = await data.eo?.importGhcn(projectId, file as File, { id: station.id, name: station.name || undefined, lon: station.lon ? Number(station.lon) : undefined, lat: station.lat ? Number(station.lat) : undefined });
            return r?.dataset;
          })
        }
      >
        Import observations
      </button>
      <h3>Station observations (NOAA NCEI)</h3>
      <div className="mapping">
        <input aria-label="NCEI stations" value={ncei.stations} onChange={(e) => setNcei({ ...ncei, stations: e.target.value })} />
        <input aria-label="NCEI elements" value={ncei.elements} onChange={(e) => setNcei({ ...ncei, elements: e.target.value })} />
      </div>
      <div className="mapping">
        <input type="date" aria-label="NCEI start" value={ncei.start} onChange={(e) => setNcei({ ...ncei, start: e.target.value })} />
        <input type="date" aria-label="NCEI end" value={ncei.end} onChange={(e) => setNcei({ ...ncei, end: e.target.value })} />
      </div>
      <input aria-label="NCEI service" value={ncei.url} onChange={(e) => setNcei({ ...ncei, url: e.target.value })} />
      <button data-tip="Download station observations"
        type="button"
        className="btn"
        disabled={busy || transport.offline}
        data-testid="ncei-add"
        onClick={() =>
          void act(async () =>
            (await data.addService(projectId, { kind: "ncei", url: ncei.url, query: { stations: ncei.stations.split(",").map((s) => s.trim()).filter(Boolean), elements: ncei.elements.split(",").map((s) => s.trim()).filter(Boolean), start: ncei.start, end: ncei.end } })).dataset,
          )
        }
      >
        Get observations
      </button>
      <h3>Forecast or reanalysis (Open-Meteo, at the map centre)</h3>
      <select
        aria-label="Weather product"
        value={om.product}
        onChange={(e) => setOm({ ...om, product: e.target.value, url: e.target.value === "reanalysis" ? "https://archive-api.open-meteo.com/v1/archive" : "https://api.open-meteo.com/v1/forecast" })}
      >
        <option value="forecast">Forecast (model output)</option>
        <option value="reanalysis">ERA5 reanalysis (modelled past weather)</option>
      </select>
      {om.product === "reanalysis" ? (
        <div className="mapping">
          <input type="date" aria-label="Reanalysis start" value={om.start} onChange={(e) => setOm({ ...om, start: e.target.value })} />
          <input type="date" aria-label="Reanalysis end" value={om.end} onChange={(e) => setOm({ ...om, end: e.target.value })} />
        </div>
      ) : (
        <input type="number" min={1} max={16} aria-label="Forecast days" value={om.days} onChange={(e) => setOm({ ...om, days: e.target.value })} />
      )}
      <input aria-label="Weather service" value={om.url} onChange={(e) => setOm({ ...om, url: e.target.value })} />
      <button
        type="button"
        className="btn"
        disabled={busy || transport.offline}
        data-testid="openmeteo-add"
        onClick={() =>
          void act(async () => {
            const c = centre();
            return (await data.addService(projectId, { kind: "openmeteo", url: om.url, query: { product: om.product, lon: Number(c.lon.toFixed(4)), lat: Number(c.lat.toFixed(4)), start: om.start, end: om.end, days: Number(om.days) } })).dataset;
          })
        }
      >
        Get {om.product === "reanalysis" ? "reanalysis" : "forecast"}
      </button>
      {msg && <p className="service-message" role="status" data-testid="weather-message">{msg}</p>}
    </section>
  );
}
