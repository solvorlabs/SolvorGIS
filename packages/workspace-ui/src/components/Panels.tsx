import { useEffect, useState } from "react";
import { change, undoChange } from "../history";
import { notify } from "../notify";
import { addBookmark, newLayer } from "../project";
import { type Workspace, useWs } from "../store";
import type { Publication } from "../transport";
import { legendSvg, projectAttribution, projectLegend, styleDocument } from "../handoff";
import { errorText } from "../data";
import { LegendView } from "./Symbology";
import { AreaData, OsmData } from "./OsmData";
import { outsideRegion } from "../online";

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

const mb = (b: number) => (b < 1048576 ? `${(b / 1024).toFixed(0)} KB` : `${(b / 1048576).toFixed(1)} MB`);

export function BrowsePanel({ ws }: { ws: Workspace }) {
  const catalog = useWs(ws, (s) => s.catalog);
  const transport = useWs(ws, (s) => s.transport);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const [q, setQ] = useState("");
  useWs(ws, (s) => s.doc.views[0]); // re-check where the map is when it moves
  const b = ws.getState().mapApi?.bounds();
  const away = !!b && outsideRegion([(b[0] + b[2]) / 2, (b[1] + b[3]) / 2], catalog.region.bbox);
  const items = catalog.datasets.filter((d) => d.kind !== "elevation" && `${d.title} ${d.provider} ${d.description}`.toLowerCase().includes(q.toLowerCase()));
  const installed = (
    <>
      <input type="search" placeholder="Search by title or provider" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search the catalogue" />
      <ul className="catalog" aria-label="Datasets">
        {items.map((d) => (
          <li key={d.logicalId} className="catalog-item">
            <div className="catalog-title">
              <strong>{d.title}</strong>
              <span className="badge">{d.kind === "raster" ? "Raster" : d.kind === "population" ? "Population" : d.geometryType}</span>
            </div>
            <p>{d.description}</p>
            <dl className="kv compact">
              <div><dt>Provider</dt><dd>{d.provider}</dd></div>
              <div><dt>Terms</dt><dd>{d.licence}</dd></div>
              <div><dt>Date</dt><dd>{d.timestamp.slice(0, 10)}</dd></div>
              <div><dt>{d.resolution ? "Resolution" : "CRS"}</dt><dd>{d.resolution ?? d.crs}</dd></div>
              <div><dt>Transfer</dt><dd>{transport.offline ? "on this device" : `≈ ${mb(d.bytes)} (shared)`}</dd></div>
            </dl>
            <div className="catalog-actions">
              <button data-tip={d.kind === "population" ? "Choose a year and field" : "Add this layer to the map"}
                type="button"
                className="btn primary"
                disabled={readOnly}
                onClick={() => {
                  if (d.kind === "population") {
                    // Year, field and count/density are chosen in the Population panel.
                    ws.setState({ panel: "population" });
                    return;
                  }
                  ws.getState().setTree((t) => [newLayer(d), ...t]);
                  ws.getState().announce(`${d.title} added to the map.`);
                  const v = ws.getState().mapApi?.bounds();
                  const b = d.bounds as [number, number, number, number];
                  if (v && (b[2] < v[0] || b[0] > v[2] || b[3] < v[1] || b[1] > v[3])) {
                    notify(`${d.title} covers ${catalog.region.name} only, so nothing shows here. For this area, use “Data for this area” at the top of Browse Data.`, {
                      action: { label: `Show ${catalog.region.name.split(",")[0]}`, run: () => ws.getState().mapApi?.fitBounds(b) },
                      ms: 10000,
                    });
                  }
                }}
              >
                {d.kind === "population" ? "Map population…" : "Add to map"}
              </button>
              <button
                type="button"
                className="btn"
                disabled
                title={transport.kind === "local" ? "Already available offline on this device" : "Offline packs: desktop app download planner (Phase 2)"}
              >
                {transport.kind === "local" ? "Available offline" : "Download for offline"}
              </button>
            </div>
          </li>
        ))}
        {items.length === 0 && <li className="muted">No datasets match “{q}”.</li>}
      </ul>
    </>
  );
  return (
    <section className="panel" aria-label="Browse data">
      <PanelHead ws={ws} title="Browse Data" />
      {away ? (
        <>
          <AreaData ws={ws} />
          <OsmData ws={ws} />
          <details className="installed-set" data-testid="installed-set">
            <summary>
              Installed data set: {catalog.region.name} (only covers that area)
            </summary>
            {installed}
          </details>
        </>
      ) : (
        <>
          <h3>Installed data set</h3>
          <p className="muted">
            {catalog.region.name} · data set {catalog.version}
          </p>
          {installed}
          <OsmData ws={ws} />
        </>
      )}
    </section>
  );
}

export function BookmarksPanel({ ws }: { ws: Workspace }) {
  const bookmarks = useWs(ws, (s) => s.doc.bookmarks);
  const mapApi = useWs(ws, (s) => s.mapApi);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const [name, setName] = useState("");
  return (
    <section className="panel" aria-label="Bookmarks">
      <PanelHead ws={ws} title="Bookmarks" />
      {!readOnly && (
        <form
          className="add-group"
          onSubmit={(e) => {
            e.preventDefault();
            const n = name.trim() || `View ${bookmarks.length + 1}`;
            ws.getState().update((d) => addBookmark(d, n));
            ws.getState().announce(`Bookmark ${n} saved.`);
            setName("");
          }}
        >
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="Bookmark name" aria-label="Bookmark name" />
          <button data-tip="Bookmark the current view" type="submit" className="btn primary">
            Save current view
          </button>
        </form>
      )}
      <ul className="bookmarks" aria-label="Saved views">
        {bookmarks.map((b) => (
          <li key={b.id}>
            <button data-tip="Go to this view" type="button" className="link-btn" onClick={() => mapApi?.flyTo([b.center[0] ?? 0, b.center[1] ?? 0], b.zoom, b.bearing ?? 0)}>
              {b.name}
            </button>
            <span className="muted"> z{b.zoom.toFixed(1)}</span>
            {!readOnly && (
              <button
                type="button"
                className="icon-btn"
                aria-label={`Delete bookmark ${b.name}`}
                data-tip="Delete this bookmark"
                onClick={() => {
                  const token = change(ws, `Delete bookmark ${b.name}`, (d) => ({ ...d, bookmarks: d.bookmarks.filter((x) => x.id !== b.id) }));
                  notify(`Deleted bookmark “${b.name}”`, { action: { label: "Undo", run: () => undoChange(ws, token) } });
                }}
              >
                ×
              </button>
            )}
          </li>
        ))}
        {bookmarks.length === 0 && <li className="muted">No bookmarks yet.</li>}
      </ul>
    </section>
  );
}

export function SharePanel({ ws, baseUrl }: { ws: Workspace; baseUrl?: string }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const revision = useWs(ws, (s) => s.revision);
  const saveState = useWs(ws, (s) => s.saveState);
  const name = useWs(ws, (s) => s.doc.name);
  const catalog = useWs(ws, (s) => s.catalog);
  const [consent, setConsent] = useState(false);
  const [title, setTitle] = useState(name);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [pubs, setPubs] = useState<Publication[]>([]);
  const [verified, setVerified] = useState<Record<string, boolean>>({});

  const refresh = () => transport.listPublications?.(projectId).then(setPubs).catch(() => undefined);
  useEffect(() => {
    void refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projectId]);

  /** Only show a link once the map is readable without credentials through the public path. */
  const verify = async (p: Publication) => {
    const r = await fetch(`/api/v1/public/${p.token}`, { credentials: "omit", cache: "no-store" });
    if (!r.ok) return false;
    const map = (await r.json()) as { dataSet: { id: string; version: string } };
    // The viewer must also be able to read the map's tiles anonymously (range request).
    const src = Object.values(catalog.sources)[0];
    if (!src) return true;
    const t = await fetch(`/data/${map.dataSet.id}/${map.dataSet.version}/${src.path}`, { credentials: "omit", headers: { Range: "bytes=0-6" } });
    if (t.status !== 206) return false;
    return new TextDecoder().decode(await t.arrayBuffer()) === "PMTiles";
  };

  const publish = async () => {
    if (!transport.publish) return;
    setBusy(true);
    setMessage(null);
    try {
      const p = await transport.publish(projectId, revision, title);
      const ok = await verify(p);
      setVerified((v) => ({ ...v, [p.token]: ok }));
      setMessage(ok ? "Published. The link below opens a read-only map without signing in." : "Published, but the public link could not be verified yet.");
      ws.getState().announce("Map published.");
      await refresh();
    } catch (e) {
      setMessage(String(e instanceof Error ? e.message : e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    for (const p of pubs) {
      if (!p.revokedAt && verified[p.token] === undefined) void verify(p).then((ok) => setVerified((v) => ({ ...v, [p.token]: ok })));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pubs]);

  return (
    <section className="panel" aria-label="Share">
      <PanelHead ws={ws} title="Share" />
      <h3>Publish online</h3>
      {transport.capabilities.publish ? (
        <>
          <label className="field">
            Public title
            <input value={title} onChange={(e) => setTitle(e.target.value)} />
          </label>
          <label className="check">
            <input type="checkbox" checked={consent} onChange={(e) => setConsent(e.target.checked)} data-testid="publish-consent" />
            I consent to publishing this map revision and its layers publicly. Anyone with the link can view it.
          </label>
          <button data-tip="Publish this revision publicly" type="button" className="btn primary" disabled={!consent || busy || saveState !== "saved"} onClick={publish} data-testid="publish">
            {saveState !== "saved" ? "Waiting for save…" : busy ? "Publishing…" : `Publish revision ${revision}`}
          </button>
          {message && <p role="status">{message}</p>}
          <ul className="publications" aria-label="Published revisions">
            {pubs.map((p) => (
              <li key={p.token}>
                <span>
                  Revision {p.revision} {p.revokedAt ? <em>(unpublished)</em> : null}
                </span>
                {!p.revokedAt && verified[p.token] && (
                  <a href={`${baseUrl ?? ""}${p.path}`} target="_blank" rel="noreferrer" data-testid="public-link">
                    {`${baseUrl ?? window.location.origin}${p.path}`}
                  </a>
                )}
                {!p.revokedAt && verified[p.token] === undefined && <span className="muted">Verifying link…</span>}
                {!p.revokedAt && (
                  <button data-tip="Take the public map offline"
                    type="button"
                    className="btn danger"
                    data-testid="unpublish"
                    onClick={async () => {
                      await transport.unpublish?.(p.token);
                      ws.getState().announce("Map unpublished.");
                      await refresh();
                    }}
                  >
                    Unpublish
                  </button>
                )}
              </li>
            ))}
          </ul>
        </>
      ) : transport.capabilities.snapshot ? (
        <>
          <p className="muted">Publishing needs a Solvor GIS account and a connection. Save a ready-to-publish snapshot now and publish it from the web app when you are online.</p>
          <button data-tip="Save a snapshot to publish later"
            type="button"
            className="btn primary"
            onClick={async () => {
              try {
                const path = await transport.saveSnapshot?.(projectId);
                setMessage(`Snapshot saved: ${path}`);
              } catch (e) {
                setMessage(String(e));
              }
            }}
          >
            Save ready-to-publish snapshot
          </button>
          {message && <p role="status">{message}</p>}
        </>
      ) : (
        <p className="muted">Publishing is not available here.</p>
      )}
      <h3>Export map</h3>
      <p className="muted">PDF and SVG (vector), PNG, JPEG and georeferenced GeoTIFF, from a print layout.</p>
      <button data-tip="Set up a page and export" type="button" className="btn" data-testid="share-print" disabled={!transport.data?.cartography} onClick={() => ws.setState({ panel: "print" })}>
        Open print layout…
      </button>
      <StyleHandoff ws={ws} />
      <h3>Offline copy</h3>
      <button data-tip="Package for use without a network" type="button" className="btn" onClick={() => ws.setState({ panel: "offline" })}>
        Package for offline use…
      </button>
    </section>
  );
}

/** Styles, legend and attribution of the visible layers, for documents and other tools. */
function StyleHandoff({ ws }: { ws: Workspace }) {
  const doc = useWs(ws, (s) => s.doc);
  const catalog = useWs(ws, (s) => s.catalog);
  const datasets = useWs(ws, (s) => s.datasets);
  const api = useWs(ws, (s) => s.transport.data?.cartography);
  const [msg, setMsg] = useState<string | null>(null);
  const ctx = { doc, catalog, datasets };
  const groups = projectLegend(ctx);
  const attribution = projectAttribution(ctx);
  const base = (doc.name || "map").replace(/[^a-zA-Z0-9_-]+/g, "-").replace(/^-|-$/g, "") || "map";
  const save = async (name: string, mime: string, text: string) => {
    setMsg(null);
    try {
      setMsg((await (api ? api.saveFile(name, mime, text) : Promise.reject(new Error("Downloads need the Solvor GIS desktop app or the hosted workspace.")))).message);
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  return (
    <>
      <h3>Styles, legend and attribution</h3>
      {groups.length === 0 ? <p className="muted">No visible vector layers.</p> : groups.map((g) => (
        <div key={g.layerId}>
          <strong style={{ fontSize: 12 }}>{g.name}</strong>
          <LegendView entries={g.entries} />
        </div>
      ))}
      <p className="attribution-note" data-testid="share-attribution">{attribution.join(" · ")}</p>
      <div className="export-row">
        <button data-tip="Save the layer styles as JSON" type="button" className="btn" data-testid="download-style" disabled={!api} onClick={() => void save(`${base}-style.json`, "application/json", `${JSON.stringify(styleDocument(ctx), null, 2)}
`)}>
          Download style (JSON)
        </button>
        <button data-tip="Save the legend as SVG" type="button" className="btn" data-testid="download-legend" disabled={!api} onClick={() => void save(`${base}-legend.svg`, "image/svg+xml", legendSvg(doc.name, groups, attribution))}>
          Download legend (SVG)
        </button>
      </div>
      {msg && <p role="status" data-testid="handoff-message">{msg}</p>}
    </>
  );
}
