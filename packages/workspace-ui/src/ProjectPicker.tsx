import type { DataSetCatalog } from "@solvor/contracts";
import { openMenu } from "./components/ContextMenu";
import { notify } from "./notify";
import { AppOverlays } from "./Workspace";
import { useEffect, useRef, useState } from "react";
import { type PackageProgress, errorText, formatBytes } from "./data";
import { blankProject, exampleProject } from "./project";
import type { ProjectSummary, StoredProject, Transport } from "./transport";
import { StartShell, relativeTime } from "./StartScreen";
import { useAsync } from "./Workspace";
import { type OnlinePlace, onlineAllowed, searchPlaces, zoomForBox } from "./online";

/** Single entry point: example project, blank project, recent projects and offline packages. */
export function ProjectPicker({
  transport,
  catalog,
  onOpen,
  header,
}: {
  transport: Transport;
  catalog: DataSetCatalog;
  onOpen: (p: StoredProject) => void;
  header?: React.ReactNode;
}) {
  const projects = useAsync<ProjectSummary[]>(() => transport.listProjects(), [transport]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [where, setWhere] = useState(false);
  const create = async (kind: "example" | "blank", place?: OnlinePlace) => {
    setBusy(true);
    setError(null);
    try {
      let doc = kind === "example" ? exampleProject(catalog) : blankProject(catalog, place ? place.name.slice(0, 200) : undefined);
      if (place) {
        const byKind: Record<string, number> = { City: 12, Town: 13, Village: 14, Suburb: 14, District: 13, Administrative: 11, State: 7, Country: 5 };
        const zoom = place.bbox ? zoomForBox(place.bbox) : (byKind[place.category] ?? 16);
        const center: [number, number] = place.bbox ? [(place.bbox[0] + place.bbox[2]) / 2, (place.bbox[1] + place.bbox[3]) / 2] : [place.lon, place.lat];
        doc = { ...doc, views: [{ ...(doc.views[0] as (typeof doc.views)[number]), center, zoom: Math.round(zoom * 100) / 100 }, ...doc.views.slice(1)] as typeof doc.views };
      }
      onOpen(await transport.createProject(doc));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  const packages = transport.data?.packages;
  const file = useRef<HTMLInputElement>(null);
  const [showPack, setShowPack] = useState(false);
  const [link, setLink] = useState("");
  const [progress, setProgress] = useState<PackageProgress | null>(null);
  useEffect(() => packages?.onProgress((p) => setProgress((old) => ({ ...old, ...p }))), [packages]);
  useEffect(() => {
    if (progress?.state === "done" && progress.projectId) void open(progress.projectId);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [progress?.state, progress?.projectId]);
  const pack = async (fn: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const open = async (id: string) => {
    setBusy(true);
    try {
      onOpen(await transport.openProject(id));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  const local = transport.kind === "local";
  return (
    <StartShell
      catalog={catalog}
      transport={transport}
      label="Projects"
      footer={
        <>
          <dl className="start-status">
            <div>
              <dt>Region</dt>
              <dd>{catalog.region.name}</dd>
            </div>
            <div>
              <dt>Data set</dt>
              <dd>{catalog.version}</dd>
            </div>
            <div>
              <dt>Connection</dt>
              <dd>
                <span className={`status-dot ${transport.offline ? "off" : "on"}`} aria-hidden="true" />
                {transport.offline ? "Offline, using data on this device" : "Online"}
              </dd>
            </div>
          </dl>
          {header && <div className="start-account">{header}</div>}
        </>
      }
    >
        <h1 className="start-title">Open a map</h1>
        <p className="start-lede">
          {local
            ? `Work anywhere in the world. Ready-made data for ${catalog.region.name} is installed on this device; elsewhere, data comes from free online sources.`
            : `Work anywhere in the world, with ready-made data for ${catalog.region.name}; elsewhere, data comes from free online sources.`}
        </p>
        <div className="start-actions">
          <button data-tip="Create a copy of the example map" type="button" className="start-action primary" disabled={busy} onClick={() => create("example")} data-testid="new-example">
            <ActionIcon kind="example" />
            <span className="start-action-text">
              <strong>Open the example project</strong>
              <span>A small map of {catalog.region.name.split(",")[0]} with one task to try</span>
            </span>
          </button>
          <button data-tip="Create an empty project" type="button" className="start-action" disabled={busy} onClick={() => setWhere((v) => !v)} aria-expanded={where} data-testid="new-blank">
            <ActionIcon kind="blank" />
            <span className="start-action-text">
              <strong>New blank project</strong>
              <span>Start from a basemap and add public data</span>
            </span>
          </button>
          <button data-tip="Install a project packaged for offline use" type="button" className="start-action" disabled={busy} onClick={() => setShowPack((v) => !v)} aria-expanded={showPack} data-testid="import-pack">
            <ActionIcon kind="import" />
            <span className="start-action-text">
              <strong>Import offline package</strong>
              <span>{packages ? "From a package link or a .sgispack file" : "Offline packages open in the desktop app"}</span>
            </span>
          </button>
        </div>
        {where && <StartWhere transport={transport} region={catalog.region.name} busy={busy} onPick={(p) => void create("blank", p)} />}
        {showPack && (
          <div className="picker-pack" data-testid="picker-pack">
            {packages ? (
              <>
                <label>
                  Package link
                  <input value={link} onChange={(e) => setLink(e.target.value)} placeholder="https://…/api/v1/packages/…" aria-label="Package link" />
                </label>
                <div className="catalog-actions">
                  <button data-tip="Download the package from this link" type="button" className="btn primary" disabled={busy || !link.trim()} data-testid="picker-pack-download" onClick={() => pack(async () => {
                    const r = await packages.download(link.trim());
                    setProgress({ id: r.id, doneBytes: 0, totalBytes: 0, filesDone: 0, filesTotal: 0, state: "downloading" });
                  })}>
                    Download
                  </button>
                  {progress && progress.state !== "done" && (
                    <button data-tip={progress.state === "downloading" ? "Pause the download" : "Continue the download"} type="button" className="btn" disabled={busy} onClick={() => pack(async () => {
                      if (progress.state === "downloading") await packages.pause(progress.id);
                      else await packages.download(link.trim());
                    })}>
                      {progress.state === "downloading" ? "Pause" : "Resume"}
                    </button>
                  )}
                  <button data-tip="Import a package file from this device" type="button" className="btn" disabled={busy} onClick={() => file.current?.click()}>
                    Choose .sgispack file…
                  </button>
                  <input ref={file} type="file" accept=".sgispack,.solvorpack" hidden data-testid="picker-pack-file" onChange={(e) => {
                    const f = e.target.files?.[0];
                    if (f) void pack(async () => open((await packages.importFile(f)).projectId));
                  }} />
                </div>
                {progress && (
                  <p className="muted" role="status" data-testid="picker-pack-progress" data-state={progress.state} data-done={progress.doneBytes} data-total={progress.totalBytes} data-resumed={progress.resumedFromBytes ?? 0} data-reused={progress.reusedBytes ?? 0}>
                    {progress.name ?? "Package"}: {progress.state} · {formatBytes(progress.doneBytes)} of {formatBytes(progress.totalBytes)} · {progress.filesDone}/{progress.filesTotal} files
                    {progress.resumedFromBytes ? ` · resumed from ${formatBytes(progress.resumedFromBytes)}` : ""}
                    {progress.reusedBytes ? ` · ${formatBytes(progress.reusedBytes)} already on this device` : ""}
                    {progress.message ? ` · ${progress.message}` : ""}
                  </p>
                )}
              </>
            ) : (
              <p className="muted">
                Build a package from a project's Offline panel, then open its link in the Solvor GIS desktop app. The package carries the
                public data, your layers and the project, so it works with no network.
              </p>
            )}
          </div>
        )}
        {error && <p className="warning" role="alert">{error}</p>}
        <h2 className="start-h2">Recent projects</h2>
        {projects.error && <p className="warning">{projects.error}</p>}
        <ul className="start-recent" aria-label="Recent projects">
          {(projects.data ?? []).map((p) => (
            <li key={p.id}>
              <button
                data-tip={`Open ${p.name}`}
                type="button"
                className="start-recent-open"
                onClick={() => open(p.id)}
                data-testid="recent-project"
                onContextMenu={(e) =>
                  openMenu(
                    e,
                    [
                      { label: "Open", run: () => open(p.id) },
                      {
                        label: "Move to the trash",
                        danger: true,
                        divider: true,
                        run: async () => {
                          if (window.confirm(`Move “${p.name}” to the trash?`)) {
                            await transport.deleteProject(p.id);
                            projects.reload();
                            notify(`Moved “${p.name}” to the trash`);
                          }
                        },
                      },
                    ],
                    { label: `${p.name} actions` },
                  )
                }
              >
                {p.name}
              </button>
              <span className="start-recent-meta">
                Edited <time dateTime={p.updatedAt} title={new Date(p.updatedAt).toLocaleString()}>{relativeTime(p.updatedAt)}</time>
              </span>
              <button data-tip="Move to the trash"
                type="button"
                className="icon-btn start-recent-delete"
                aria-label={`Delete ${p.name}`}
                title="Move to the trash"
                onClick={async () => {
                  if (window.confirm(`Move “${p.name}” to the trash?`)) {
                    await transport.deleteProject(p.id);
                    projects.reload();
                  }
                }}
              >
                <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true">
                  <path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.7 8.5h5.6l.7-8.5" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
                </svg>
              </button>
            </li>
          ))}
          {projects.data?.length === 0 && <li className="start-empty">No projects yet. Open the example project to see what Solvor GIS can do with this region.</li>}
        </ul>
        <AppOverlays />
    </StartShell>
  );
}

/** "Where do you want to work?": a place anywhere (online search) or the installed region. */
function StartWhere({ transport, region, busy, onPick }: { transport: Transport; region: string; busy: boolean; onPick: (p?: OnlinePlace) => void }) {
  const [q, setQ] = useState("");
  const [places, setPlaces] = useState<OnlinePlace[]>([]);
  const [msg, setMsg] = useState<string | null>(null);
  const online = onlineAllowed({ network: typeof navigator === "undefined" || navigator.onLine !== false, transport });
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.focus(), []);
  useEffect(() => {
    const text = q.trim();
    if (!online || text.length < 2) {
      setPlaces([]);
      setMsg(null);
      return;
    }
    const ctl = new AbortController();
    const t = setTimeout(() => {
      searchPlaces(text, undefined, 6, ctl.signal)
        .then((p) => {
          setPlaces(p);
          setMsg(p.length ? null : "No places found. Try a city or a full address.");
        })
        .catch((e: unknown) => !ctl.signal.aborted && setMsg(`Place search is not available: ${e instanceof Error ? e.message : String(e)}`));
    }, 250);
    return () => {
      clearTimeout(t);
      ctl.abort();
    };
  }, [q, online]);
  const short = region.split(",")[0];
  return (
    <div className="start-where" data-testid="start-where">
      <h2 className="start-h2">Where do you want to work?</h2>
      {online ? (
        <>
          <input ref={input} type="search" value={q} onChange={(e) => setQ(e.target.value)} placeholder="Search a city, address or place" aria-label="Where do you want to work?" data-testid="start-where-search" />
          {places.length > 0 && (
            <ul className="start-where-list" aria-label="Places">
              {places.map((p) => (
                <li key={p.id}>
                  <button type="button" className="start-where-place" disabled={busy} onClick={() => onPick(p)} data-tip={`Start a project at ${p.name}`}>
                    <strong>{p.label}</strong>
                    <span className="muted"> {p.category}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}
          {msg && <p className="muted">{msg}</p>}
        </>
      ) : (
        <p className="muted">Offline: a new project starts in {short}. Online basemaps and place search need a connection.</p>
      )}
      <button type="button" className="btn" disabled={busy} onClick={() => onPick()} data-testid="start-where-region">
        Start in {short} (installed data)
      </button>
    </div>
  );
}

function ActionIcon({ kind }: { kind: "example" | "blank" | "import" }) {
  const common = { fill: "none", stroke: "currentColor", strokeWidth: 1.5, strokeLinecap: "round" as const, strokeLinejoin: "round" as const };
  return (
    <svg className="start-action-icon" width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
      {kind === "example" && <path {...common} d="M2.5 5l5-2 5 2 5-2v12l-5 2-5-2-5 2zM7.5 3v12M12.5 5v12" />}
      {kind === "blank" && <path {...common} d="M10 4v12M4 10h12" />}
      {kind === "import" && <path {...common} d="M10 3v9M6.5 8.5L10 12l3.5-3.5M3.5 13v3h13v-3" />}
    </svg>
  );
}
