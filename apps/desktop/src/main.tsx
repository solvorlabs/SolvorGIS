import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { DataSetCatalog } from "@solvor/contracts";
import {
  ConflictError,
  CrashGuard,
  ProjectPicker,
  type ProofScenario,
  type StoredProject,
  type Transport,
  ViewerMessage,
  setHostInfo,
  setTestSession,
} from "@solvor/workspace-ui/shell";
import "@solvor/workspace-ui/styles.css";
import { lazy, StrictMode, Suspense, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { localData } from "./data";

const Workspace = lazy(async () => ({ default: (await import("@solvor/workspace-ui/workspace")).Workspace }));
const ProofWorkspace = lazy(async () => ({ default: (await import("@solvor/workspace-ui/proof-workspace")).ProofWorkspace }));

type StartupCatalog = { Ok: DataSetCatalog } | { Err: { message: string } };

interface LaunchInfo {
  launch: { proof: ProofScenario | null; offline: boolean };
  startedUnixMs: number;
  platform: string;
  forcedOffline: boolean;
  /** False when SOLVOR_NO_TOUR is set (automated test sessions). */
  tour?: boolean;
  /** SOLVOR_TEST_SESSION: draw stored basemaps only. */
  testSession?: boolean;
  version?: string;
  arch?: string;
  webview?: string | null;
  startupCatalog?: StartupCatalog;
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

function DesktopApp({ transport, startupCatalog }: { transport: Transport; startupCatalog?: StartupCatalog }) {
  const [catalog, setCatalog] = useState<DataSetCatalog | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [project, setProject] = useState<StoredProject | null>(null);
  const [flush, setFlush] = useState<(() => Promise<void>) | null>(null);

  useEffect(() => {
    if (startupCatalog) {
      if ("Ok" in startupCatalog) setCatalog(startupCatalog.Ok);
      else setError(startupCatalog.Err.message);
      return;
    }
    transport.catalog().then(setCatalog).catch((e: unknown) => setError(String(e instanceof Error ? e.message : e)));
  }, [transport, startupCatalog]);

  // Finish any pending autosave before the window closes.
  useEffect(() => {
    const unlisten = getCurrentWindow().onCloseRequested(async () => {
      if (flush) await flush();
    });
    return () => {
      void unlisten.then((u) => u());
    };
  }, [flush]);

  // Start-up budget: the start screen is ready for input (time and memory recorded by the host).
  useEffect(() => {
    if (catalog && !project) void call("app_ready", { stage: "picker" }).catch(() => undefined);
    // Once per launch: only the first time the start screen appears.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [catalog]);

  if (error) return <ViewerMessage title="Data not available" text={`The public data set could not be opened: ${error}`} />;
  if (!catalog) return <ViewerMessage title="Opening…" text="Verifying the public data set on this device." />;
  if (!project) return <ProjectPicker transport={transport} catalog={catalog} onOpen={setProject} />;
  return (
    <Suspense fallback={<ViewerMessage title="Opening…" text="" />}>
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
    </Suspense>
  );
}

// The window opens fullscreen (tauri.conf.json) unless Settings turned that off; F11 leaves and
// re-enters it, as in browsers.
const FULLSCREEN_KEY = "solvor.fullscreen";
function startFullscreen(): boolean {
  try {
    return localStorage.getItem(FULLSCREEN_KEY) !== "0";
  } catch {
    return true;
  }
}
if (!startFullscreen()) void getCurrentWindow().setFullscreen(false).catch(() => undefined);

// The webview's own right-click menu (Back, Reload, Inspect…) is not part of the app. Text fields
// and selected text keep it for cut, copy and paste; the app's own menus prevent it themselves.
document.addEventListener("contextmenu", (e) => {
  if (e.defaultPrevented) return;
  const t = e.target as HTMLElement | null;
  const editable = t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement || Boolean(t?.isContentEditable);
  if (!editable && !window.getSelection()?.toString()) e.preventDefault();
});

window.addEventListener("keydown", (e) => {
  if (e.key !== "F11" || e.repeat) return;
  e.preventDefault();
  const w = getCurrentWindow();
  void w.isFullscreen().then((on) => w.setFullscreen(!on)).catch(() => undefined);
});

const info = await invoke<LaunchInfo>("launch_config", { includeCatalog: true });
const transport = localTransport(info);
setTestSession(info.testSession === true);
const OS_NAME: Record<string, string> = { windows: "Windows", macos: "macOS", linux: "Linux" };
setHostInfo({
  host: "desktop",
  version: info.version ?? "0.3.0",
  platform: OS_NAME[info.platform] ?? info.platform,
  details: { ...(info.webview ? { WebView: info.webview } : {}), ...(info.arch ? { Architecture: info.arch } : {}) },
  saveFile: async (name, text) => `Saved ${(await call<{ path: string }>("save_export_file", { name, text, dir: null })).path}`,
  updates: {
    check: () => call("update_check"),
    install: () => call("update_install"),
  },
  fullscreen: {
    startup: startFullscreen(),
    set(on) {
      try {
        localStorage.setItem(FULLSCREEN_KEY, on ? "1" : "0");
      } catch {
        // Storage unavailable: the choice applies to this session only.
      }
      void getCurrentWindow().setFullscreen(on).catch(() => undefined);
    },
  },
});
const rootEl = document.getElementById("root");
if (!rootEl) throw new Error("missing #root element");
createRoot(rootEl).render(
  <StrictMode>
    {info.launch.proof ? (
      <CrashGuard name="Solvor GIS" variant="screen">
        <Suspense fallback={<ViewerMessage title="Opening…" text="" />}>
          <ProofWorkspace transport={transport} proof={{ scenario: info.launch.proof, processStartUnixMs: info.startedUnixMs }} />
        </Suspense>
      </CrashGuard>
    ) : (
      <CrashGuard name="Solvor GIS" variant="screen">
        <DesktopApp transport={transport} startupCatalog={info.startupCatalog} />
      </CrashGuard>
    )}
  </StrictMode>,
);
