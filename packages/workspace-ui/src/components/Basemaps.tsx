/**
 * Basemaps in the interface: the gallery in the layer list (built-in kinds, the user's own
 * basemaps, a status line) and the Basemaps dialog with three tabs: map styles (which free
 * provider, online or stored maps), offline areas (download part of a basemap, desktop) and
 * your basemaps (a style link, tile link, PMTiles link, tile file or image).
 */
import { useEffect, useState } from "react";
import { PMTiles } from "pmtiles";
import { retryBasemap } from "../basemapLoader";
import {
  BASEMAP_KINDS,
  type BasemapKind,
  type CustomBasemap,
  KIND_LABEL,
  type OfflineArea,
  PROVIDERS,
  type Provider,
  bestMaxZoom,
  choiceFor,
  estimateDownload,
  isBuiltInKind,
  providerById,
} from "../basemaps";
import { copyText } from "../clipboard";
import { type BasemapProgress, errorText, formatBytes } from "../data";
import { hostInfo } from "../diagnostics";
import { change, undoChange } from "../history";
import { notify } from "../notify";
import { type Workspace, useWs } from "../store";
import { openDialog } from "./Dialogs";
import { GuideLink } from "./Guides";

const SWATCH: Record<string, string> = {
  street: "linear-gradient(135deg,#f2efe9 55%,#a8cbe8 55%)",
  satellite: "linear-gradient(135deg,#3d4a33,#7a7c62)",
  terrain: "linear-gradient(135deg,#cfcabd,#8f8a7e)",
  none: "#f6f5f2",
  custom: "repeating-linear-gradient(45deg,#dfe7ea 0 6px,#cfdadf 6px 12px)",
};

const newId = (prefix: string) => `${prefix}-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;

function setBasemap(ws: Workspace, value: string) {
  const s = ws.getState();
  if (s.readOnly) ws.setState({ doc: { ...s.doc, basemap: value } });
  else s.update((d) => ({ ...d, basemap: value }));
}

// ------------------------------------------------------------------ gallery

export function BasemapGallery({ ws }: { ws: Workspace }) {
  const basemap = useWs(ws, (s) => s.doc.basemap);
  const customList = useWs(ws, (s) => s.doc.basemaps?.custom);
  const custom = customList ?? [];
  const readOnly = useWs(ws, (s) => s.readOnly);
  const status = useWs(ws, (s) => s.basemapStatus);
  const region = useWs(ws, (s) => s.catalog.region.name);
  const items: Array<{ value: string; title: string; tip: string; swatch: string }> = [
    { value: "street", title: "Street", tip: "Street basemap", swatch: SWATCH.street as string },
    { value: "satellite", title: "Satellite", tip: "Satellite basemap", swatch: SWATCH.satellite as string },
    { value: "terrain", title: "Terrain", tip: "Terrain basemap", swatch: SWATCH.terrain as string },
    { value: "none", title: "None", tip: "No basemap", swatch: SWATCH.none as string },
    ...custom.map((c) => ({ value: `custom:${c.id}`, title: c.name, tip: `${c.name} (your basemap)`, swatch: SWATCH.custom as string })),
  ];
  const stored = status?.plan.mode === "installed";
  return (
    <div className="basemap-block">
      <fieldset className="basemaps" aria-label="Basemap">
        <legend>
          Basemap
          <button type="button" className="link-btn basemap-settings" data-tip="Providers, offline areas and your own basemaps" data-testid="basemap-settings" onClick={() => openDialog("basemaps", "styles")}>
            Settings
          </button>
        </legend>
        {items.map((b) => (
          <label key={b.value} className={`basemap ${basemap === b.value ? "active" : ""}`} data-tip={b.tip}>
            <input type="radio" name="basemap" value={b.value} checked={basemap === b.value} onChange={() => setBasemap(ws, b.value)} />
            <span className="swatch" style={{ background: b.swatch }} aria-hidden="true" />
            <span className="basemap-title">{b.title}</span>
          </label>
        ))}
        {!readOnly && (
          <button type="button" className="basemap basemap-add" data-tip="Add your own basemap" data-testid="basemap-add" onClick={() => openDialog("basemaps", "add")}>
            <span className="swatch" aria-hidden="true">+</span>
            <span className="basemap-title">Add</span>
          </button>
        )}
      </fieldset>
      {status && basemap !== "none" && (
        <p className={`basemap-status ${status.error ? "error" : ""}`} role="status" data-testid="basemap-status">
          {status.loading ? `Loading ${status.label.replace(/, online$/, "")}…` : status.error ? `Could not load ${status.label.replace(/, online$/, "")}: ${status.error}` : status.label}
          {stored && status.plan.mode === "installed" && status.plan.reason !== "automated" && <span className="muted"> · covers {region}</span>}
          {status.error && (
            <button type="button" className="link-btn" onClick={() => retryBasemap(ws)}>
              Retry
            </button>
          )}
        </p>
      )}
    </div>
  );
}

// ------------------------------------------------------------------ dialog

export type BasemapTab = "styles" | "offline" | "add";

export function BasemapDialogBody({ ws, tab, setTab }: { ws: Workspace; tab: BasemapTab; setTab: (t: BasemapTab) => void }) {
  const tabs: Array<{ id: BasemapTab; label: string }> = [
    { id: "styles", label: "Map styles" },
    { id: "offline", label: "Offline areas" },
    { id: "add", label: "Your basemaps" },
  ];
  return (
    <div className="basemap-dialog">
      <div className="tabs" role="tablist" aria-label="Basemap settings">
        {tabs.map((t) => (
          <button
            key={t.id}
            type="button"
            role="tab"
            id={`bm-tab-${t.id}`}
            aria-selected={tab === t.id}
            aria-controls={`bm-panel-${t.id}`}
            className={`tab ${tab === t.id ? "on" : ""}`}
            data-tip=""
            onClick={() => setTab(t.id)}
            onKeyDown={(e) => {
              const i = tabs.findIndex((x) => x.id === tab);
              if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
                e.preventDefault();
                const next = tabs[(i + (e.key === "ArrowRight" ? 1 : tabs.length - 1)) % tabs.length] as (typeof tabs)[number];
                setTab(next.id);
                document.getElementById(`bm-tab-${next.id}`)?.focus();
              }
            }}
          >
            {t.label}
          </button>
        ))}
      </div>
      <div role="tabpanel" id={`bm-panel-${tab}`} aria-labelledby={`bm-tab-${tab}`}>
        {tab === "styles" && <StylesTab ws={ws} />}
        {tab === "offline" && <OfflineTab ws={ws} />}
        {tab === "add" && <AddTab ws={ws} />}
      </div>
    </div>
  );
}

function TermsLink({ p }: { p: Provider }) {
  const web = hostInfo().host === "web";
  return web ? (
    <a href={p.termsUrl} target="_blank" rel="noreferrer">
      Terms
    </a>
  ) : (
    <button type="button" className="link-btn" data-tip="Copy the address of the terms" onClick={() => void copyText(p.termsUrl, "Address")}>
      {p.termsUrl.replace(/^https:\/\//, "")}
    </button>
  );
}

function StylesTab({ ws }: { ws: Workspace }) {
  const doc = useWs(ws, (s) => s.doc);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const set = (kind: BasemapKind, patch: { provider?: string; source?: "auto" | "device" }) => {
    const cur = choiceFor(ws.getState().doc, kind);
    change(ws, `${KIND_LABEL[kind]} basemap settings`, (d) => ({
      ...d,
      basemaps: { ...d.basemaps, [kind]: { provider: patch.provider ?? cur.provider.id, source: patch.source ?? cur.source } },
    }));
  };
  return (
    <div className="bm-styles">
      <p className="modal-lede">
        Basemaps load online from free providers and cover the whole world. With no connection, Solvor GIS shows the offline areas you downloaded, or the map stored with the installed data.
      </p>
      {BASEMAP_KINDS.map((kind) => {
        const { provider, source } = choiceFor(doc, kind);
        return (
          <section key={kind} className="settings-group" aria-labelledby={`bm-kind-${kind}`}>
            <h3 id={`bm-kind-${kind}`}>{KIND_LABEL[kind]}</h3>
            <div className="provider-list" role="radiogroup" aria-labelledby={`bm-kind-${kind}`}>
              {PROVIDERS.filter((p) => p.kind === kind).map((p) => (
                <label key={p.id} className={`provider-opt ${provider.id === p.id ? "on" : ""}`}>
                  <input type="radio" name={`bm-provider-${kind}`} checked={provider.id === p.id} disabled={readOnly} onChange={() => set(kind, { provider: p.id })} data-testid={`provider-${p.id}`} />
                  <span>
                    <strong>
                      {p.by} {p.name}
                    </strong>
                    <span className="provider-desc">{p.description}</span>
                    <span className="provider-terms">
                      {p.terms} <TermsLink p={p} />
                    </span>
                  </span>
                </label>
              ))}
            </div>
            <fieldset className="choice" disabled={readOnly}>
              <legend>Where the map comes from</legend>
              <div className="choice-row">
                <label className={`choice-opt ${source === "auto" ? "on" : ""}`}>
                  <input type="radio" name={`bm-source-${kind}`} checked={source === "auto"} onChange={() => set(kind, { source: "auto" })} />
                  Online (stored maps when offline)
                </label>
                <label className={`choice-opt ${source === "device" ? "on" : ""}`}>
                  <input type="radio" name={`bm-source-${kind}`} checked={source === "device"} onChange={() => set(kind, { source: "device" })} />
                  Only maps stored on this device
                </label>
              </div>
            </fieldset>
          </section>
        );
      })}
      <GuideLink id="basemaps" />
    </div>
  );
}

// ------------------------------------------------------------------ offline areas

function OfflineTab({ ws }: { ws: Workspace }) {
  const doc = useWs(ws, (s) => s.doc);
  const files = useWs(ws, (s) => s.transport.data?.basemaps);
  const projectId = useWs(ws, (s) => s.projectId);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const offlineHost = useWs(ws, (s) => s.transport.offline);
  const areas = doc.basemaps?.offline ?? [];
  const [kind, setKind] = useState<BasemapKind>(isBuiltInKind(doc.basemap) ? doc.basemap : "street");
  const [bbox, setBbox] = useState<[number, number, number, number] | null>(() => ws.getState().mapApi?.bounds() ?? null);
  const provider = choiceFor(doc, kind).provider;
  const limits = provider.offline;
  const [maxZoom, setMaxZoom] = useState(() => (bbox && limits ? bestMaxZoom(kind, bbox, limits) : 12));
  const [name, setName] = useState("");
  const [progress, setProgress] = useState<BasemapProgress | null>(null);
  const [jobId, setJobId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (bbox && limits) setMaxZoom(bestMaxZoom(kind, bbox, limits));
  }, [kind, bbox, limits]);
  useEffect(() => files?.onProgress?.((p) => p.jobId === jobId && setProgress(p)), [files, jobId]);

  const est = bbox ? estimateDownload(kind, bbox, 0, maxZoom) : null;
  const over = !!(est && limits && (est.tiles > limits.maxTiles || est.bytes > limits.maxBytes));
  const busy = jobId !== null;

  const download = async () => {
    if (!files?.download || !bbox || !limits) return;
    const id = newId("dl");
    setJobId(id);
    setError(null);
    setProgress({ jobId: id, state: "downloading", doneTiles: 0, totalTiles: est?.tiles ?? 0, bytes: 0 });
    try {
      const r = await files.download(projectId, {
        jobId: id,
        kind,
        provider: provider.id,
        bbox,
        minzoom: 0,
        maxzoom: maxZoom,
        styleUrl: provider.styleUrl,
        tiles: provider.raster?.tiles,
        dem: provider.hillshade ? { tiles: provider.hillshade.tiles, maxzoom: Math.min(maxZoom, provider.hillshade.maxzoom) } : undefined,
        limits: { maxTiles: limits.maxTiles, maxBytes: limits.maxBytes, parallel: limits.parallel },
      });
      const area: OfflineArea = {
        id: newId("off"),
        kind,
        provider: provider.id,
        name: (name.trim() || `${KIND_LABEL[kind]} near ${((bbox[1] + bbox[3]) / 2).toFixed(3)}, ${((bbox[0] + bbox[2]) / 2).toFixed(3)}`).slice(0, 100),
        bbox: bbox.map((v) => Number(v.toFixed(6))) as [number, number, number, number],
        minzoom: 0,
        maxzoom: maxZoom,
        fileId: r.fileId,
        tiles: r.tiles,
        bytes: r.bytes,
        createdAt: new Date().toISOString(),
      };
      change(ws, `Download ${area.name}`, (d) => ({ ...d, basemaps: { ...d.basemaps, offline: [...(d.basemaps?.offline ?? []), area] } }));
      notify(`Saved for offline use: ${area.name} (${formatBytes(r.bytes)})`, { tone: "success" });
      setName("");
    } catch (e) {
      setError(errorText(e));
    } finally {
      setJobId(null);
    }
  };

  const remove = async (a: OfflineArea) => {
    if (!window.confirm(`Delete the offline area “${a.name}” from this device?`)) return;
    try {
      await files?.remove(projectId, a.fileId);
    } catch (e) {
      notify(`Could not delete the files: ${errorText(e)}`, { tone: "error" });
    }
    change(ws, `Delete ${a.name}`, (d) => ({ ...d, basemaps: { ...d.basemaps, offline: (d.basemaps?.offline ?? []).filter((x) => x.id !== a.id) } }));
    notify(`Deleted offline area “${a.name}”`);
  };

  return (
    <div className="bm-offline">
      <p className="modal-lede">Download part of a basemap to use it with no connection. Downloads are stored with this project on this device.</p>
      {!files?.download ? (
        <p className="muted" data-testid="offline-desktop-only">
          Offline areas are downloaded in the Solvor GIS desktop app. In the browser, online basemaps need a connection.
        </p>
      ) : readOnly ? (
        <p className="muted">This project is read-only.</p>
      ) : (
        <section className="settings-group" aria-label="Download an area">
          <h3>Download an area</h3>
          <div className="bm-form">
            <label className="field">
              Basemap
              <select value={kind} onChange={(e) => setKind(e.target.value as BasemapKind)} disabled={busy}>
                {BASEMAP_KINDS.map((k) => (
                  <option key={k} value={k}>
                    {KIND_LABEL[k]}: {choiceFor(doc, k).provider.by} {choiceFor(doc, k).provider.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="field">
              Name
              <input value={name} onChange={(e) => setName(e.target.value)} placeholder="e.g. City centre" maxLength={100} disabled={busy} data-testid="offline-name" />
            </label>
          </div>
          {!limits ? (
            <p className="warning">{provider.by} does not allow downloads for offline use. Choose an OpenFreeMap style under Map styles.</p>
          ) : (
            <>
              <div className="bm-area">
                <span>
                  Area: the current map view
                  {bbox && <span className="muted"> ({bbox.map((v) => v.toFixed(3)).join(", ")})</span>}
                </span>
                <button type="button" className="link-btn" onClick={() => setBbox(ws.getState().mapApi?.bounds() ?? null)} disabled={busy}>
                  Use the current view
                </button>
              </div>
              <label className="field">
                Most detail: zoom {maxZoom} ({zoomWord(maxZoom)})
                <input type="range" min={0} max={limits.maxZoom} value={maxZoom} onChange={(e) => setMaxZoom(Number(e.target.value))} disabled={busy} aria-label="Most detail (zoom level)" data-testid="offline-zoom" />
              </label>
              {est && (
                <p className={over ? "warning" : "muted"} data-testid="offline-estimate">
                  About {est.tiles.toLocaleString()} tiles, {formatBytes(est.bytes)}.{" "}
                  {over
                    ? `${provider.by} allows up to ${limits.maxTiles.toLocaleString()} tiles or ${formatBytes(limits.maxBytes)} per download: zoom in or lower the detail.`
                    : `Limit: ${limits.maxTiles.toLocaleString()} tiles or ${formatBytes(limits.maxBytes)}.`}
                </p>
              )}
              <div className="catalog-actions">
                <button type="button" className="btn primary" disabled={busy || over || !bbox || offlineHost} onClick={() => void download()} data-testid="offline-download">
                  {busy ? "Downloading…" : "Download"}
                </button>
                {busy && files.cancel && (
                  <button type="button" className="btn" onClick={() => jobId && void files.cancel?.(jobId)}>
                    Cancel
                  </button>
                )}
              </div>
              {progress && busy && (
                <div className="bm-progress" role="status">
                  <progress max={Math.max(1, progress.totalTiles)} value={progress.doneTiles} />
                  <span className="muted">
                    {progress.state === "writing" ? "Saving…" : `${progress.doneTiles.toLocaleString()} of ${progress.totalTiles.toLocaleString()} tiles · ${formatBytes(progress.bytes)}`}
                  </span>
                </div>
              )}
              {offlineHost && <p className="muted">Working offline: connect to download.</p>}
            </>
          )}
          {error && (
            <p className="warning" role="alert">
              {error}
            </p>
          )}
        </section>
      )}
      <section className="settings-group" aria-label="Downloaded areas">
        <h3>Downloaded areas</h3>
        {areas.length === 0 ? (
          <p className="muted">None yet.</p>
        ) : (
          <ul className="bm-list">
            {areas.map((a) => (
              <li key={a.id}>
                <span>
                  <strong>{a.name}</strong>
                  <span className="muted">
                    {" "}
                    {KIND_LABEL[a.kind]} · {providerById(a.provider)?.name ?? a.provider} · zoom {a.minzoom}–{a.maxzoom} · {formatBytes(a.bytes ?? 0)}
                  </span>
                </span>
                <span className="bm-actions">
                  <button type="button" className="link-btn" onClick={() => ws.getState().mapApi?.fitBounds(a.bbox as [number, number, number, number])}>
                    Show
                  </button>
                  {!readOnly && (
                    <button type="button" className="link-btn danger" onClick={() => void remove(a)}>
                      Delete
                    </button>
                  )}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
      <GuideLink id="basemaps-offline" />
    </div>
  );
}

function zoomWord(z: number): string {
  if (z <= 6) return "countries";
  if (z <= 9) return "regions";
  if (z <= 11) return "cities";
  if (z <= 13) return "neighbourhoods";
  return "streets";
}

// ------------------------------------------------------------------ your basemaps

type AddType = "style" | "xyz" | "pmtiles" | "file" | "image";
const ADD_TYPES: Array<{ id: AddType; label: string; hint: string }> = [
  { id: "style", label: "Map style link (style.json)", hint: "https://example.org/styles/basic/style.json" },
  { id: "xyz", label: "Raster tiles link (XYZ)", hint: "https://tiles.example.org/{z}/{x}/{y}.png" },
  { id: "pmtiles", label: "PMTiles link", hint: "https://example.org/region.pmtiles" },
  { id: "file", label: "Tile file (.pmtiles or .mbtiles)", hint: "" },
  { id: "image", label: "Image file (GeoTIFF)", hint: "" },
];

/** Layer layout of vector tiles: picks the style that draws them. */
export function schemaOf(layerIds: string[]): "openmaptiles" | "protomaps" | "other" {
  const has = (x: string) => layerIds.includes(x);
  if (has("transportation") && has("place") && has("water")) return "openmaptiles";
  if (has("roads") && has("places") && has("earth")) return "protomaps";
  return "other";
}

function AddTab({ ws }: { ws: Workspace }) {
  const doc = useWs(ws, (s) => s.doc);
  const data = useWs(ws, (s) => s.transport.data);
  const projectId = useWs(ws, (s) => s.projectId);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const offline = useWs(ws, (s) => s.transport.offline);
  const custom = doc.basemaps?.custom ?? [];
  const [type, setType] = useState<AddType>("style");
  const [url, setUrl] = useState("");
  const [file, setFile] = useState<File | null>(null);
  const [name, setName] = useState("");
  const [attribution, setAttribution] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const kind = ADD_TYPES.find((t) => t.id === type) as (typeof ADD_TYPES)[number];
  const needsFile = type === "file" || type === "image";
  const canFile = type === "file" ? !!data?.basemaps : !!data;

  const add = async () => {
    setBusy(true);
    setError(null);
    try {
      const base = { id: newId("bm"), name: name.trim().slice(0, 100), attribution: attribution.trim().slice(0, 500) };
      if (!base.name) throw new Error("Give the basemap a name.");
      if (!base.attribution) throw new Error("Add the attribution the map's owner asks for, e.g. “© OpenStreetMap contributors”.");
      let c: CustomBasemap;
      if (type === "style") {
        const r = await fetch(url.trim());
        if (!r.ok) throw new Error(`The style link returned HTTP ${r.status}.`);
        const s = (await r.json().catch(() => null)) as { version?: number; layers?: unknown[]; sources?: object } | null;
        if (!s || s.version !== 8 || !Array.isArray(s.layers) || !s.sources) throw new Error("This link is not a MapLibre style (style.json version 8).");
        c = { ...base, type: "style", url: url.trim(), tileType: "vector" };
      } else if (type === "xyz") {
        const u = url.trim();
        if (!/\{z\}/.test(u) || !/\{x\}/.test(u) || !/\{y\}/.test(u)) throw new Error("A tile link needs {z}, {x} and {y} in it.");
        const probe = await fetch(u.replace("{z}", "0").replace("{x}", "0").replace("{y}", "0")).catch(() => null);
        if (!probe || !probe.ok || !(probe.headers.get("content-type") ?? "").startsWith("image/")) {
          throw new Error(`The tile link did not return an image${probe ? ` (HTTP ${probe.status})` : ""}. Check the address and that the service allows use from other sites.`);
        }
        c = { ...base, type: "xyz", url: u, tileType: "raster", maxzoom: 19 };
      } else if (type === "pmtiles") {
        const p = new PMTiles(url.trim());
        const h = await p.getHeader().catch(() => null);
        if (!h) throw new Error("This link is not a PMTiles archive, or it does not allow range requests from other sites.");
        const meta = (await p.getMetadata().catch(() => ({}))) as { vector_layers?: Array<{ id: string }> };
        const vector = h.tileType === 1;
        c = { ...base, type: "pmtiles", url: url.trim(), tileType: vector ? "vector" : "raster", schema: vector ? schemaOf((meta.vector_layers ?? []).map((l) => l.id)) : undefined, minzoom: h.minZoom, maxzoom: h.maxZoom, bounds: [h.minLon, h.minLat, h.maxLon, h.maxLat] };
      } else if (type === "file") {
        if (!file || !data?.basemaps) throw new Error("Choose a .pmtiles or .mbtiles file.");
        const f = await data.basemaps.importFile(projectId, file);
        c = { ...base, type: "file", fileId: f.fileId, tileType: f.tileType, schema: f.tileType === "vector" ? f.schema : undefined, minzoom: f.minzoom, maxzoom: f.maxzoom, bounds: f.bounds };
      } else {
        if (!file || !data) throw new Error("Choose a GeoTIFF image.");
        const probe = await data.upload([file]);
        const raster = probe.report.rasters[0];
        if (!raster) throw new Error("This file is not an image Solvor GIS can read (GeoTIFF or JPEG2000).");
        const r = await data.import(projectId, probe.uploadId, { key: raster.key, name: base.name });
        c = { ...base, type: "dataset", datasetId: r.dataset.id, tileType: "raster", ...(r.dataset.bbox ? { bounds: r.dataset.bbox } : {}) };
      }
      const token = change(ws, `Add basemap ${c.name}`, (d) => ({ ...d, basemap: `custom:${c.id}`, basemaps: { ...d.basemaps, custom: [...(d.basemaps?.custom ?? []), c] } }));
      notify(`Added basemap “${c.name}”`, { tone: "success", action: { label: "Undo", run: () => undoChange(ws, token) } });
      setUrl("");
      setFile(null);
      setName("");
      setAttribution("");
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async (c: CustomBasemap) => {
    if (c.type === "file" && c.fileId) {
      if (!window.confirm(`Delete “${c.name}” and its tile file from this project?`)) return;
      await data?.basemaps?.remove(projectId, c.fileId).catch(() => undefined);
    }
    const token = change(ws, `Remove basemap ${c.name}`, (d) => ({
      ...d,
      basemap: d.basemap === `custom:${c.id}` ? "street" : d.basemap,
      basemaps: { ...d.basemaps, custom: (d.basemaps?.custom ?? []).filter((x) => x.id !== c.id) },
    }));
    notify(`Removed basemap “${c.name}”`, c.type === "file" ? {} : { action: { label: "Undo", run: () => undoChange(ws, token) } });
  };

  return (
    <div className="bm-add">
      <p className="modal-lede">Use your own map as the background: a style or tile link from a map service, a tile file of your region, or an aerial or drone image.</p>
      {!readOnly && (
        <section className="settings-group" aria-label="Add a basemap">
          <h3>Add a basemap</h3>
          <div className="bm-form">
            <label className="field">
              Type
              <select value={type} onChange={(e) => (setType(e.target.value as AddType), setError(null))} data-testid="add-basemap-type">
                {ADD_TYPES.map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.label}
                  </option>
                ))}
              </select>
            </label>
            <label className="field">
              Name
              <input value={name} onChange={(e) => setName(e.target.value)} maxLength={100} placeholder="e.g. City aerial 2024" data-testid="add-basemap-name" />
            </label>
          </div>
          {needsFile ? (
            canFile ? (
              <label className="field">
                File
                <input type="file" accept={type === "file" ? ".pmtiles,.mbtiles" : ".tif,.tiff,.jp2"} onChange={(e) => setFile(e.target.files?.[0] ?? null)} data-testid="add-basemap-file" />
              </label>
            ) : (
              <p className="muted">Tile files can be stored with projects in the desktop app and on the hosted service.</p>
            )
          ) : (
            <label className="field">
              Address
              <input type="url" value={url} onChange={(e) => setUrl(e.target.value)} placeholder={kind.hint} data-testid="add-basemap-url" />
            </label>
          )}
          <label className="field">
            Attribution (shown on the map and on prints)
            <input value={attribution} onChange={(e) => setAttribution(e.target.value)} maxLength={500} placeholder="e.g. © OpenStreetMap contributors" data-testid="add-basemap-attribution" />
          </label>
          <div className="catalog-actions">
            <button type="button" className="btn primary" disabled={busy || (!needsFile && (!url.trim() || offline)) || (needsFile && !file)} onClick={() => void add()} data-testid="add-basemap">
              {busy ? "Adding…" : "Add basemap"}
            </button>
          </div>
          {error && (
            <p className="warning" role="alert" data-testid="add-basemap-error">
              {error}
            </p>
          )}
        </section>
      )}
      <section className="settings-group" aria-label="Your basemaps">
        <h3>Your basemaps</h3>
        {custom.length === 0 ? (
          <p className="muted">None yet.</p>
        ) : (
          <ul className="bm-list">
            {custom.map((c) => (
              <li key={c.id}>
                <span>
                  <strong>{c.name}</strong>
                  <span className="muted">
                    {" "}
                    {ADD_TYPES.find((t) => t.id === (c.type === "dataset" ? "image" : c.type))?.label.replace(/ \(.*\)$/, "")} · {c.attribution}
                  </span>
                </span>
                <span className="bm-actions">
                  <button type="button" className="link-btn" onClick={() => setBasemap(ws, `custom:${c.id}`)} disabled={doc.basemap === `custom:${c.id}`}>
                    {doc.basemap === `custom:${c.id}` ? "In use" : "Use"}
                  </button>
                  {!readOnly && (
                    <button type="button" className="link-btn danger" onClick={() => void remove(c)}>
                      Remove
                    </button>
                  )}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
      <GuideLink id="basemaps-custom" />
    </div>
  );
}
