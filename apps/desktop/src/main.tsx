import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { DataSetCatalog } from "@solvor/contracts";
import {
  ConflictError,
  ProjectPicker,
  type ProofScenario,
  ProofWorkspace,
  type StoredProject,
  type Transport,
  ViewerMessage,
  Workspace,
} from "@solvor/workspace-ui";
import "@solvor/workspace-ui/styles.css";
import { StrictMode, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { localData } from "./data";

interface LaunchInfo {
  launch: { proof: ProofScenario | null; offline: boolean };
  startedUnixMs: number;
  platform: string;
  forcedOffline: boolean;
  /** False when SOLVOR_NO_TOUR is set (automated test sessions). */
  tour?: boolean;
}

/** Typed command errors from the Rust adapter. */
async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    const err = e as { code?: string; message?: string };
    if (err?.code === "conflict") throw new ConflictError(err.message);
    throw new Error(err?.message ?? String(e), { cause: e });
  }
}

/** Local transport: typed Tauri commands plus the solvor:// protocol for data files. */
function localTransport(info: LaunchInfo): Transport {
  // Windows/Android expose custom protocols as http://<scheme>.localhost.
  const base = info.platform === "windows" || info.platform === "android" ? "http://solvor.localhost" : "solvor://localhost";
  return {
    kind: "local",
    offline: info.launch.offline || info.forcedOffline,
    capabilities: { publish: false, snapshot: true, accounts: false },
    resourceUrl: (path) => (/^(pack|tiles|bench)\//.test(path) ? `${base}/${path}` : `${base}/data/${path}`),
    catalog: () => call("catalog"),
    listProjects: () => call("list_projects"),
    createProject: (document) => call("create_project", { document }),
    openProject: (id) => call("open_project", { id }),
    saveProject: (id, document, baseRevision) => call("save_project", { id, document, baseRevision }),
    deleteProject: (id) => call("delete_project", { id }),
    queryFeatures: (query) => call("query_features", { query }),
    getFeatures: (datasetLogicalId, ids) => call("get_features", { datasetLogicalId, ids }),
    sampleElevation: async (points) => (await call<Array<{ elevationM: number | null }>>("sample_elevation", { points })).map((s) => s.elevationM),
    saveSnapshot: (id) => call("save_snapshot", { id }),
    data: localData(base),
    sampleMemory: () => invoke("sample_memory"),
    hostStats: () => invoke("rust_stats"),
    report: (report) => invoke("proof_report", { report }),
  };
}

function DesktopApp({ transport }: { transport: Transport }) {
  const [catalog, setCatalog] = useState<DataSetCatalog | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [project, setProject] = useState<StoredProject | null>(null);
  const [flush, setFlush] = useState<(() => Promise<void>) | null>(null);

  useEffect(() => {
    transport.catalog().then(setCatalog).catch((e: unknown) => setError(String(e instanceof Error ? e.message : e)));
  }, [transport]);

  // Finish any pending autosave before the window closes.
  useEffect(() => {
    const unlisten = getCurrentWindow().onCloseRequested(async () => {
      if (flush) await flush();
    });
    return () => {
      void unlisten.then((u) => u());
    };
  }, [flush]);

  if (error) return <ViewerMessage title="Data not available" text={`The public data set could not be opened: ${error}`} />;
  if (!catalog) return <ViewerMessage title="Opening…" text="Verifying the public data set on this device." />;
  if (!project) return <ProjectPicker transport={transport} catalog={catalog} onOpen={setProject} />;
  return (
    <Workspace
      key={project.id}
      tour={info.tour !== false}
      transport={transport}
      catalog={project.catalog ?? catalog}
      project={project}
      onOpenProject={async (id) => {
        if (flush) await flush();
        setProject(await transport.openProject(id));
      }}
      onExit={async () => {
        if (flush) await flush();
        setProject(null);
      }}
      registerFlush={(f) => setFlush(() => f)}
    />
  );
}

// The window opens fullscreen (tauri.conf.json); F11 leaves and re-enters it, as in browsers.
window.addEventListener("keydown", (e) => {
  if (e.key !== "F11" || e.repeat) return;
  e.preventDefault();
  const w = getCurrentWindow();
  void w.isFullscreen().then((on) => w.setFullscreen(!on)).catch(() => undefined);
});

const info = await invoke<LaunchInfo>("launch_config");
const transport = localTransport(info);
const rootEl = document.getElementById("root");
if (!rootEl) throw new Error("missing #root element");
createRoot(rootEl).render(
  <StrictMode>
    {info.launch.proof ? (
      <ProofWorkspace transport={transport} proof={{ scenario: info.launch.proof, processStartUnixMs: info.startedUnixMs }} />
    ) : (
      <DesktopApp transport={transport} />
    )}
  </StrictMode>,
);
