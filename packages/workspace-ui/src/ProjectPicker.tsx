import type { DataSetCatalog } from "@solvor/contracts";
import { ThemeSelect } from "./theme";
import { useEffect, useRef, useState } from "react";
import { type PackageProgress, errorText, formatBytes } from "./data";
import { blankProject, exampleProject } from "./project";
import type { ProjectSummary, StoredProject, Transport } from "./transport";
import { useAsync } from "./Workspace";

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
  const create = async (kind: "example" | "blank") => {
    setBusy(true);
    setError(null);
    try {
      onOpen(await transport.createProject(kind === "example" ? exampleProject(catalog) : blankProject(catalog)));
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
  return (
    <main className="picker" aria-label="Projects">
      <div className="picker-card">
        <div className="picker-top">
          {header}
          <ThemeSelect />
        </div>
        <h1>Solvor GIS</h1>
        <p className="muted">
          {catalog.region.name} public data · {transport.offline ? "working offline from data on this device" : "online"}
        </p>
        <div className="picker-actions">
          <button type="button" className="btn primary big" disabled={busy} onClick={() => create("example")} data-testid="new-example">
            Open the example project
            <span>A small map of Delft with one task to try</span>
          </button>
          <button type="button" className="btn big" disabled={busy} onClick={() => create("blank")} data-testid="new-blank">
            New blank project
            <span>Start from a basemap and add public data</span>
          </button>
          <button type="button" className="btn big" disabled={busy} onClick={() => setShowPack((v) => !v)} aria-expanded={showPack} data-testid="import-pack">
            Import offline package
            <span>{packages ? "From a package link or a .solvorpack file" : "Offline packages open in the desktop app"}</span>
          </button>
        </div>
        {showPack && (
          <div className="picker-pack" data-testid="picker-pack">
            {packages ? (
              <>
                <label>
                  Package link
                  <input value={link} onChange={(e) => setLink(e.target.value)} placeholder="https://…/api/v1/packages/…" aria-label="Package link" />
                </label>
                <div className="catalog-actions">
                  <button type="button" className="btn primary" disabled={busy || !link.trim()} data-testid="picker-pack-download" onClick={() => pack(async () => {
                    const r = await packages.download(link.trim());
                    setProgress({ id: r.id, doneBytes: 0, totalBytes: 0, filesDone: 0, filesTotal: 0, state: "downloading" });
                  })}>
                    Download
                  </button>
                  {progress && progress.state !== "done" && (
                    <button type="button" className="btn" disabled={busy} onClick={() => pack(async () => {
                      if (progress.state === "downloading") await packages.pause(progress.id);
                      else await packages.download(link.trim());
                    })}>
                      {progress.state === "downloading" ? "Pause" : "Resume"}
                    </button>
                  )}
                  <button type="button" className="btn" disabled={busy} onClick={() => file.current?.click()}>
                    Choose .solvorpack file…
                  </button>
                  <input ref={file} type="file" accept=".solvorpack" hidden data-testid="picker-pack-file" onChange={(e) => {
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
                Build a package from a project's Offline panel, then open its link in the Solvor desktop app. The package carries the
                public data, your layers and the project, so it works with no network.
              </p>
            )}
          </div>
        )}
        {error && <p className="warning" role="alert">{error}</p>}
        <h2>Recent projects</h2>
        {projects.error && <p className="warning">{projects.error}</p>}
        <ul className="recent" aria-label="Recent projects">
          {(projects.data ?? []).map((p) => (
            <li key={p.id}>
              <button type="button" className="link-btn" onClick={() => open(p.id)} data-testid="recent-project">
                {p.name}
              </button>
              <span className="muted"> · revision {p.revision} · {new Date(p.updatedAt).toLocaleString()}</span>
              <button
                type="button"
                className="icon-btn"
                aria-label={`Delete ${p.name}`}
                onClick={async () => {
                  if (window.confirm(`Move “${p.name}” to the trash?`)) {
                    await transport.deleteProject(p.id);
                    projects.reload();
                  }
                }}
              >
                ×
              </button>
            </li>
          ))}
          {projects.data?.length === 0 && <li className="muted">No projects yet.</li>}
        </ul>
      </div>
    </main>
  );
}
