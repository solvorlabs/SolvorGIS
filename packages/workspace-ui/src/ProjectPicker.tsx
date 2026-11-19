import type { DataSetCatalog } from "@solvor/contracts";
import { useState } from "react";
import { blankProject, exampleProject } from "./project";
import type { ProjectSummary, StoredProject, Transport } from "./transport";
import { useAsync } from "./Workspace";

/** Single entry point: example project, blank project, recent projects and (later) offline packs. */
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
        {header}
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
          <button type="button" className="btn big" disabled title="Offline pack import arrives with the download planner">
            Import offline pack
            <span>Coming with offline downloads</span>
          </button>
        </div>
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
