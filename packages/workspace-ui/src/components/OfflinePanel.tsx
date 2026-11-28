import { useEffect, useRef, useState } from "react";
import { GuideLink } from "./Guides";
import { type Estimate, type HostedPackage, type InstalledPackage, type PackageRequest, type StorageInfo, type UserDataApi, errorText, formatBytes } from "../data";
import { packageBasemap } from "../basemaps";
import { onlineAllowed, outsideRegion } from "../online";
import { type Workspace, useWs } from "../store";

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

function usePackageRequest(ws: Workspace) {
  const doc = useWs(ws, (s) => s.doc);
  const datasets = useWs(ws, (s) => s.datasets);
  const [minZoom, setMin] = useState(12);
  const [maxZoom, setMax] = useState(15);
  const [name, setName] = useState(doc.name);
  // Outside the installed region its products have nothing for the area: off by default.
  const [startAway] = useState(() => {
    const st = ws.getState();
    const b = st.mapApi?.bounds();
    return !!b && outsideRegion([(b[0] + b[2]) / 2, (b[1] + b[3]) / 2], st.catalog.region.bbox);
  });
  const [imagery, setImagery] = useState(!startAway);
  const [layers, setLayers] = useState(true);
  const [search, setSearch] = useState(!startAway);
  const [routing, setRouting] = useState(!startAway);
  const [population, setPopulation] = useState(!startAway);
  const [withBasemap, setWithBasemap] = useState(true);
  const online = useWs(ws, (s) => onlineAllowed(s));
  const region = useWs(ws, (s) => s.catalog.region);
  useWs(ws, (s) => s.doc.views[0]); // the area is the current view
  const view = ws.getState().mapApi?.bounds() ?? (region.bbox as [number, number, number, number]);
  const away = outsideRegion([(view[0] + view[2]) / 2, (view[1] + view[3]) / 2], region.bbox);
  // The on-screen online basemap, downloaded for the area when the package is built.
  const bm = online ? packageBasemap(doc, view, maxZoom, name.trim() || doc.name) : null;
  const req = (): PackageRequest => {
    const b = ws.getState().mapApi?.bounds() ?? ws.getState().catalog.region.bbox as [number, number, number, number];
    const userIds: string[] = [];
    const walk = (ns: typeof doc.layerTree) => ns.forEach((n) => (n.kind === "layer" ? n.source.userDatasetId && datasets[n.source.userDatasetId] && userIds.push(n.source.userDatasetId) : walk(n.children)));
    walk(doc.layerTree);
    const basemap = withBasemap && online ? packageBasemap(doc, b, maxZoom, name.trim() || doc.name)?.request : undefined;
    return { name, bbox: b, minZoom, maxZoom, project: ws.getState().doc, userLayers: layers ? userIds : [], includeImagery: imagery, includeSearch: search, includeRouting: routing, includePopulation: population, ...(basemap ? { basemap } : {}) };
  };
  const only = away ? " (installed area only)" : "";
  const form = (
    <div className="pkg-form">
      <label className="field">
        Package name
        <input value={name} onChange={(e) => setName(e.target.value)} aria-label="Package name" />
      </label>
      <p className="muted">Area: the current map view. Zoom levels:</p>
      <div className="mapping">
        <label className="field inline">
          from
          <input type="number" min={0} max={18} value={minZoom} onChange={(e) => setMin(Number(e.target.value))} aria-label="Minimum zoom" style={{ width: 60 }} />
        </label>
        <label className="field inline">
          to
          <input type="number" min={0} max={18} value={maxZoom} onChange={(e) => setMax(Number(e.target.value))} aria-label="Maximum zoom" style={{ width: 60 }} />
        </label>
      </div>
      {bm && (
        <label className="check" data-testid="pkg-basemap">
          <input type="checkbox" checked={withBasemap} onChange={(e) => setWithBasemap(e.target.checked)} />
          Include the basemap for this area ({bm.provider.name} by {bm.provider.by}, up to zoom {bm.request.maxzoom}, about {formatBytes(bm.estimate.bytes)}). Downloaded when the package is built.
        </label>
      )}
      {away && !bm && <p className="muted small">The basemap on screen cannot be downloaded (a custom basemap or one without offline downloads); the package will have no basemap here.</p>}
      <label className="check">
        <input type="checkbox" checked={imagery} onChange={(e) => setImagery(e.target.checked)} />
        Include satellite imagery{only}
      </label>
      <label className="check">
        <input type="checkbox" checked={layers} onChange={(e) => setLayers(e.target.checked)} />
        Include this project's own layers
      </label>
      <label className="check">
        <input type="checkbox" checked={search} onChange={(e) => setSearch(e.target.checked)} />
        Place search index (whole region){only}
      </label>
      <label className="check">
        <input type="checkbox" checked={routing} onChange={(e) => setRouting(e.target.checked)} />
        Routing graph (whole region){only}
      </label>
      <label className="check">
        <input type="checkbox" checked={population} onChange={(e) => setPopulation(e.target.checked)} />
        Population (WorldPop){only}
      </label>
    </div>
  );
  return { req, form };
}

function EstimateView({ est }: { est: Estimate }) {
  return (
    <div className="estimate" data-testid="estimate">
      <p>
        <strong>{formatBytes(est.totalBytes)}</strong> · {est.tiles.toLocaleString()} tiles
      </p>
      <table className="sample">
        <tbody>
          {est.entries.filter((e) => e.role !== "style").map((e) => (
            <tr key={e.path}>
              <td>{e.role}</td>
              <td>{formatBytes(e.bytes)}</td>
              <td className="muted">{e.exact ? "exact" : "estimate"}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {est.warnings.map((w) => (
        <p key={w} className="warning">
          {w}
        </p>
      ))}
    </div>
  );
}

function HostedPackages({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const { req, form } = usePackageRequest(ws);
  const [est, setEst] = useState<Estimate | null>(null);
  const [built, setBuilt] = useState<HostedPackage | null>(null);
  const [list, setList] = useState<Array<{ token: string; name: string; totalBytes: number; createdAt: string; manifestUrl: string; containerUrl: string }>>([]);
  const [msg, setMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const data = transport.data;
  useEffect(() => {
    void data?.listPackages?.(projectId).then(setList).catch(() => undefined);
  }, [data, projectId, built]);
  if (!data) return null;
  const origin = window.location.origin;
  return (
    <>
      {form}
      <div className="catalog-actions">
        <button data-tip="Estimate the package size" type="button" className="btn" disabled={busy} data-testid="pkg-estimate" onClick={async () => {
          setBusy(true);
          setMsg(null);
          try {
            setEst(await data.estimate(projectId, req()));
          } catch (e) {
            setMsg(errorText(e));
          } finally {
            setBusy(false);
          }
        }}>
          Estimate size
        </button>
        <button data-tip="Build the offline package" type="button" className="btn primary" disabled={busy} data-testid="pkg-build" onClick={async () => {
          setBusy(true);
          setMsg(null);
          try {
            if (!data.buildPackage) throw new Error("this host cannot build packages");
            setBuilt(await data.buildPackage(projectId, req()));
          } catch (e) {
            setMsg(errorText(e));
          } finally {
            setBusy(false);
          }
        }}>
          {busy ? "Working…" : "Build package"}
        </button>
      </div>
      {est && <EstimateView est={est} />}
      {built && (
        <div className="pkg-built" data-testid="pkg-built">
          <p>
            Package ready: {formatBytes(built.manifest.totalBytes)}. Paste this link in the Solvor GIS desktop app (Offline → Install from link):
          </p>
          <input readOnly value={`${origin}${built.manifestUrl}`} aria-label="Package link" data-testid="pkg-link" onFocus={(e) => e.target.select()} />
          <a className="btn" href={built.containerUrl} download data-testid="pkg-file">
            Download as file
          </a>
        </div>
      )}
      {list.length > 0 && (
        <>
          <h3>Packages</h3>
          <ul className="pkg-list">
            {list.map((p) => (
              <li key={p.token}>
                {p.name} · {formatBytes(p.totalBytes)} · <a href={p.containerUrl} download>file</a>
                <input readOnly value={`${origin}${p.manifestUrl}`} aria-label={`${p.name} link`} onFocus={(e) => e.target.select()} />
              </li>
            ))}
          </ul>
        </>
      )}
      {msg && <p className="import-result error" role="alert">{msg}</p>}
    </>
  );
}

function DevicePackages({ ws, onOpenProject }: { ws: Workspace; onOpenProject?: (id: string) => void }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const progress = useWs(ws, (s) => s.packageProgress);
  const api = transport.data?.packages;
  const { req, form } = usePackageRequest(ws);
  const [link, setLink] = useState("");
  const [storage, setStorage] = useState<StorageInfo | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [est, setEst] = useState<Estimate | null>(null);
  const file = useRef<HTMLInputElement>(null);
  const reload = async () => api && setStorage(await api.storage());
  useEffect(() => {
    void reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api]);
  useEffect(() => {
    if (Object.values(progress).some((p) => p.state === "done" || p.state === "error")) void reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [progress]);
  if (!api || !transport.data) return null;
  const act = async (fn: () => Promise<string | undefined>) => {
    setMsg(null);
    try {
      const m = await fn();
      if (m) setMsg(m);
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  return (
    <>
      <h3>Install from link</h3>
      <div className="mapping">
        <input value={link} onChange={(e) => setLink(e.target.value)} placeholder="https://…/api/v1/packages/…" aria-label="Package link" data-testid="pkg-install-link" />
        <button data-tip="Download the package" type="button" className="btn primary" disabled={!link.trim() || transport.offline} data-testid="pkg-install" onClick={() => act(async () => {
          const r = await api.download(link.trim());
          ws.setState({ packageProgress: { ...ws.getState().packageProgress, [r.id]: { id: r.id, doneBytes: 0, totalBytes: 0, filesDone: 0, filesTotal: 0, state: "downloading" } } });
          return undefined;
        })}>
          Download
        </button>
      </div>
      {Object.values(progress).map((p) => (
        <div key={p.id} className="pkg-progress" data-testid="pkg-progress" data-state={p.state}>
          <span>{p.name ?? p.id}</span>
          <progress max={p.totalBytes || 1} value={p.doneBytes} aria-label={`${p.name ?? "package"} download`} />
          <span className="muted">
            {formatBytes(p.doneBytes)} / {formatBytes(p.totalBytes)} · {p.state}
            {p.message ? ` · ${p.message}` : ""}
          </span>
          {p.state === "downloading" && (
            <button data-tip="Pause the download" type="button" className="btn" data-testid="pkg-pause" onClick={() => act(async () => {
              await api.pause(p.id);
              return undefined;
            })}>
              Pause
            </button>
          )}
          {p.state === "paused" && link && (
            <button data-tip="Continue the download" type="button" className="btn" data-testid="pkg-resume" onClick={() => act(async () => {
              await api.download(link.trim());
              ws.setState({ packageProgress: { ...ws.getState().packageProgress, [p.id]: { ...p, state: "downloading" } } });
              return undefined;
            })}>
              Resume
            </button>
          )}
          {p.state === "done" && p.projectId && onOpenProject && (
            <button data-tip="Open the installed project" type="button" className="btn primary" data-testid="pkg-open" onClick={() => onOpenProject(p.projectId as string)}>
              Open project
            </button>
          )}
        </div>
      ))}
      <h3>Package file</h3>
      <div className="catalog-actions">
        <button data-tip="Import a package file" type="button" className="btn" onClick={() => file.current?.click()}>
          Import .sgispack…
        </button>
        <input ref={file} type="file" accept=".sgispack,.solvorpack" hidden data-testid="pkg-file-input" onChange={(e) => {
          const f = e.target.files?.[0];
          if (f) void act(async () => {
            const r = await api.importFile(f);
            await reload();
            if (onOpenProject) onOpenProject(r.projectId);
            return `Imported ${r.manifest.name}.`;
          });
        }} />
      </div>
      {transport.data?.tools && <ToolPacks tools={transport.data.tools} />}
      <h3>Build from this device</h3>
      {form}
      <div className="catalog-actions">
        <button data-tip="Estimate the package size" type="button" className="btn" onClick={() => act(async () => {
          if (transport.data) setEst(await transport.data.estimate(projectId, req()));
          return undefined;
        })}>
          Estimate size
        </button>
        <button data-tip="Save the package as a file" type="button" className="btn" onClick={() => act(async () => {
          const r = await api.buildFile(projectId, req());
          return `Saved ${r.path} (${formatBytes(r.bytes)})`;
        })}>
          Save package file
        </button>
      </div>
      {est && <EstimateView est={est} />}
      <h3>Storage</h3>
      {storage && (
        <div data-testid="storage">
          <p className="muted">
            {storage.workspace} · {formatBytes(storage.blobBytes)} on disk for {formatBytes(storage.packages.logicalBytes)} of packages (shared files stored once)
          </p>
          <ul className="pkg-list" data-testid="pkg-installed">
            {storage.packages.packages.map((p: InstalledPackage) => (
              <li key={p.id}>
                <strong>{p.name}</strong> · {formatBytes(p.bytes)} ({formatBytes(p.sharedBytes)} shared)
                <span className="row-actions">
                  {p.projectId && onOpenProject && <button data-tip="Open this package's project" type="button" className="link-btn" onClick={() => onOpenProject(p.projectId as string)}>Open</button>}
                  <button data-tip="Check the files are intact" type="button" className="link-btn" onClick={() => act(async () => {
                    const bad = await api.verify(p.id);
                    return bad.length ? `${bad.length} damaged file(s); use Repair.` : "All files verified.";
                  })}>Verify</button>
                  <button data-tip="Download damaged files again" type="button" className="link-btn" onClick={() => act(async () => {
                    await api.repair(p.id);
                    return "Repair started.";
                  })}>Repair</button>
                  <button data-tip="Save as a .sgispack file" type="button" className="link-btn" onClick={() => act(async () => `Saved ${(await api.exportFile(p.id)).path}`)}>Save file</button>
                  <button data-tip="Delete this package" type="button" className="link-btn danger" onClick={() => act(async () => {
                    const r = await api.remove(p.id);
                    await reload();
                    return `Removed; freed ${formatBytes(r.freedBytes)}.`;
                  })}>Delete</button>
                </span>
              </li>
            ))}
          </ul>
          <button data-tip="Free space from unused files" type="button" className="btn" onClick={() => act(async () => {
            const r = await api.cleanup();
            await reload();
            return `Freed ${formatBytes(r.freedBytes)}.`;
          })}>
            Clean up unused data
          </button>
        </div>
      )}
      {msg && <p className="service-message" role="status" data-testid="offline-message">{msg}</p>}
    </>
  );
}

/** Signed tool packs (desktop): what is installed, and installing one from local media. */
function ToolPacks({ tools }: { tools: NonNullable<UserDataApi["tools"]> }) {
  const [list, setList] = useState<Awaited<ReturnType<typeof tools.list>> | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const reload = () => void tools.list().then(setList).catch((e) => setMsg(errorText(e)));
  useEffect(reload, [tools]);
  const label: Record<string, string> = { "routing-worker": "Routing (directions, drive-time areas, travel matrices)" };
  return (
    <section aria-labelledby="tools-h" data-testid="tool-packs">
      <h3 id="tools-h">Tools</h3>
      <p className="muted small">
        Routing ships with the app. A signed tool pack (.sgistool) updates or repairs it from local media, without a connection; the signature and
        every file are checked before it is used, and the previous version is kept.
      </p>
      {list && list.tools.length > 0 && (
        <ul className="pkg-list">
          {list.tools.map((t) => (
            <li key={t.id}>
              <strong>{label[t.id] ?? t.id}</strong> <span className="muted">version {t.version}</span>{" "}
              {t.verified ? <span className="badge">verified</span> : <span className="warning small">damaged: the bundled version is used</span>}
            </li>
          ))}
        </ul>
      )}
      <div className="catalog-actions">
        <button type="button" className="btn" disabled={busy} onClick={() => input.current?.click()} data-tip="Install a signed tool pack file">
          {busy ? "Checking…" : "Install a tool pack…"}
        </button>
        <input
          ref={input}
          type="file"
          accept=".sgistool"
          hidden
          data-testid="tool-file-input"
          onChange={(e) => {
            const f = e.target.files?.[0];
            e.target.value = "";
            if (!f) return;
            setBusy(true);
            setMsg(null);
            tools
              .importFile(f)
              .then((r) => {
                setMsg(`Installed ${label[r.tool.id] ?? r.tool.id} ${r.tool.version}${r.tool.previous ? ` (version ${r.tool.previous} is kept)` : ""}. It is used from the next route.`);
                reload();
              })
              .catch((err) => setMsg(errorText(err)))
              .finally(() => setBusy(false));
          }}
        />
      </div>
      {msg && (
        <p className="service-message" role="status" data-testid="tool-message">
          {msg}
        </p>
      )}
    </section>
  );
}

export function OfflinePanel({ ws, onOpenProject }: { ws: Workspace; onOpenProject?: (id: string) => void }) {
  const transport = useWs(ws, (s) => s.transport);
  return (
    <section className="panel offline-panel" aria-label="Offline maps" data-testid="offline-panel">
      <PanelHead ws={ws} title="Offline" />
      <GuideLink id="packages" />
      {transport.data?.packages ? <DevicePackages ws={ws} onOpenProject={onOpenProject} /> : <HostedPackages ws={ws} />}
    </section>
  );
}
