import type { DataSetCatalog, PublicMap } from "@solvor/contracts";
import {
  ConflictError,
  CrashGuard,
  ProjectPicker,
  StartShell,
  type StoredProject,
  type Transport,
  ViewerMessage,
  setHostInfo,
  useAsync,
} from "@solvor/workspace-ui/shell";
import "@solvor/workspace-ui/styles.css";
import { StrictMode, useEffect, useMemo, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { hostedData, type InitialWorkspaceLists } from "./data";

const loadWorkspace = () => import("@solvor/workspace-ui/workspace");
const loadPublicViewer = () => import("@solvor/workspace-ui/public-viewer");

// Fetch the appropriate UI in parallel with the initial API requests on direct map visits.
if (window.location.pathname.startsWith("/p/")) void loadWorkspace().catch(() => undefined);
if (window.location.pathname.startsWith("/m/")) void loadPublicViewer().catch(() => undefined);

class HttpError extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

async function api<T>(method: string, path: string, body?: unknown): Promise<T> {
  const res = await fetch(`/api/v1${path}`, {
    method,
    credentials: "same-origin",
    headers: { ...(body !== undefined ? { "Content-Type": "application/json" } : {}), ...(method !== "GET" ? { "X-Solvor-Request": "1" } : {}) },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (res.status === 204) return undefined as T;
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    if (res.status === 409 && path.startsWith("/projects/") && method === "PUT") throw new ConflictError(data.message);
    throw new HttpError(res.status, data.message ?? res.statusText);
  }
  return data as T;
}

interface ProjectBootstrap extends Pick<InitialWorkspaceLists, "datasets" | "jobs"> {
  account: { email: string };
  catalog: DataSetCatalog;
  project: StoredProject;
}

const initialPath = window.location.pathname;
const initialProject = /^\/p\/(project_[A-Za-z0-9]+)$/.exec(initialPath)?.[1];
let directProject = initialProject
  ? api<ProjectBootstrap>("GET", `/projects/${initialProject}/bootstrap`)
      .then((opened) => opened?.project?.id === initialProject && opened.account?.email && opened.catalog?.id ? opened : null)
      .catch(() => null)
  : null;

/** Hosted transport: same-origin API with session cookie; data from the versioned /data path. */
function hostedTransport(catalog: DataSetCatalog, initial?: { current: InitialWorkspaceLists | null }): Transport {
  const dataBase = `${window.location.origin}/data/${catalog.id}/${catalog.version}`;
  return {
    kind: "hosted",
    offline: false,
    capabilities: { publish: true, snapshot: false, accounts: true },
    resourceUrl: (p) => `${dataBase}/${p}`,
    catalog: async () => catalog,
    listProjects: () => api("GET", "/projects"),
    createProject: (document) => api("POST", "/projects", { document }),
    openProject: (id) => api("GET", `/projects/${id}`),
    saveProject: async (id, document, baseRevision) => (await api<{ revision: number }>("PUT", `/projects/${id}`, { baseRevision, document })).revision,
    deleteProject: (id) => api("DELETE", `/projects/${id}`),
    queryFeatures: (q) => api("POST", "/query", q),
    getFeatures: async (datasetLogicalId, ids) => (await api<{ features: never[] }>("POST", "/features", { datasetLogicalId, ids })).features,
    sampleElevation: async (points) => (await api<{ samples: Array<{ elevationM: number | null }> }>("POST", "/elevation", { points })).samples.map((s) => s.elevationM),
    publish: (projectId, revision, title) => api("POST", `/projects/${projectId}/publications`, { revision, consent: true, title }),
    listPublications: (projectId) => api("GET", `/projects/${projectId}/publications`),
    unpublish: (token) => api("DELETE", `/publications/${token}`),
    data: hostedData(initial),
    sampleMemory: async () => null,
    hostStats: async () => null,
    report: async () => undefined,
  };
}

function navigate(path: string) {
  window.history.pushState(null, "", path);
  window.dispatchEvent(new PopStateEvent("popstate"));
}

function usePath(): string {
  const [path, setPath] = useState(window.location.pathname);
  useEffect(() => {
    const on = () => setPath(window.location.pathname);
    window.addEventListener("popstate", on);
    return () => window.removeEventListener("popstate", on);
  }, []);
  return path;
}

function SignIn({ catalog, transport, onDone }: { catalog: DataSetCatalog; transport: Transport; onDone: (email: string) => void }) {
  const [mode, setMode] = useState<"signin" | "register">("signin");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <StartShell catalog={catalog} transport={transport} label={mode === "signin" ? "Sign in" : "Create account"}>
      <h1 className="start-title">{mode === "signin" ? "Sign in to Solvor GIS" : "Create your Solvor GIS account"}</h1>
      <p className="start-lede">Your projects and published maps, anywhere in the world.</p>
      <form
        className="start-form auth-form"
        onSubmit={async (e) => {
          e.preventDefault();
          setBusy(true);
          setError(null);
          try {
            const u = await api<{ email: string }>("POST", mode === "signin" ? "/auth/login" : "/auth/register", { email, password });
            onDone(u.email);
          } catch (err) {
            setError(err instanceof Error ? err.message : String(err));
          } finally {
            setBusy(false);
          }
        }}
      >
        <label className="field">
          Email
          <input type="email" autoComplete="email" required value={email} onChange={(e) => setEmail(e.target.value)} />
        </label>
        <label className="field">
          Password {mode === "register" && <span className="muted">(at least 10 characters)</span>}
          <input type="password" autoComplete={mode === "signin" ? "current-password" : "new-password"} required minLength={mode === "register" ? 10 : 1} value={password} onChange={(e) => setPassword(e.target.value)} />
        </label>
        {error && <p className="warning" role="alert">{error}</p>}
        <button type="submit" className="btn primary" disabled={busy}>
          {mode === "signin" ? "Sign in" : "Create account"}
        </button>
        <button type="button" className="link-btn" onClick={() => setMode(mode === "signin" ? "register" : "signin")}>
          {mode === "signin" ? "New here? Create an account" : "Already have an account? Sign in"}
        </button>
      </form>
    </StartShell>
  );
}

function AccountBar({ email, onSignOut }: { email: string; onSignOut: () => void }) {
  return (
    <span className="account">
      <span className="muted">{email}</span>{" "}
      <button data-tip="Sign out of Solvor GIS" type="button" className="link-btn" onClick={onSignOut}>
        Sign out
      </button>
    </span>
  );
}

function PublicMapRoute({ token, catalog }: { token: string; catalog: DataSetCatalog }) {
  const [state, setState] = useState<{ map?: PublicMap; gone?: boolean; missing?: boolean }>({});
  const viewer = useAsync(loadPublicViewer, []);
  useEffect(() => {
    // Revalidate every load so an unpublished map stops rendering immediately for direct
    // visitors; shared caches still honour the bounded 60 s lifetime.
    fetch(`/api/v1/public/${token}`, { credentials: "omit", cache: "no-cache" })
      .then(async (r) => (r.status === 410 ? setState({ gone: true }) : r.ok ? setState({ map: await r.json() }) : setState({ missing: true })))
      .catch(() => setState({ missing: true }));
  }, [token]);
  const transport = useMemo(() => {
    if (!state.map) return null;
    const base = `${window.location.origin}/data/${state.map.dataSet.id}/${state.map.dataSet.version}`;
    return { ...hostedTransport(catalog), resourceUrl: (p: string) => `${base}/${p}`, capabilities: { publish: false, snapshot: false, accounts: false } };
  }, [state.map, catalog]);
  if (state.gone) return <ViewerMessage title="Map no longer published" text="The owner has unpublished this map." />;
  if (state.missing) return <ViewerMessage title="Map not found" text="Check the link and try again." />;
  if (viewer.error) throw new Error(viewer.error);
  if (!state.map || !transport || !viewer.data) return <ViewerMessage title="Loading map…" text="" />;
  const { PublicViewer } = viewer.data;
  return <PublicViewer map={state.map} catalog={catalog} transport={transport} />;
}

function App() {
  const path = usePath();
  const catalog = useAsync<DataSetCatalog>(async () => (await directProject)?.catalog ?? fetch("/api/v1/catalog").then((r) => r.json()), []);
  const [me, setMe] = useState<{ email: string } | null | undefined>(undefined);
  const [project, setProject] = useState<StoredProject | null>(null);
  const [flush, setFlush] = useState<(() => Promise<void>) | null>(null);
  const firstLists = useRef<InitialWorkspaceLists | null>(null);

  useEffect(() => {
    if (path !== initialPath) {
      directProject = null;
      firstLists.current = null;
    }
    if (path.startsWith("/m/")) return;
    let live = true;
    void (async () => {
      const opened = await directProject;
      if (!live) return;
      directProject = null;
      if (opened) {
        firstLists.current = { projectId: opened.project.id, datasets: opened.datasets, jobs: opened.jobs };
        setProject(opened.project);
        setMe(opened.account);
      } else {
        const account = await api<{ email: string }>("GET", "/auth/me").catch(() => null);
        if (live) setMe(account);
      }
    })();
    return () => { live = false; };
  }, [path]);

  const transport = useMemo(() => (catalog.data ? hostedTransport(catalog.data, firstLists) : null), [catalog.data]);
  const projectId = path.startsWith("/p/") ? path.slice(3) : null;
  const workspace = useAsync(() => projectId ? loadWorkspace() : Promise.resolve(null), [projectId]);

  useEffect(() => {
    if (!transport || !me || !projectId) return;
    if (project?.id === projectId) return;
    transport.openProject(projectId).then(setProject).catch(() => navigate("/"));
  }, [transport, me, projectId, project?.id]);

  useEffect(() => {
    const before = () => void flush?.();
    window.addEventListener("pagehide", before);
    return () => window.removeEventListener("pagehide", before);
  }, [flush]);

  if (catalog.error) return <ViewerMessage title="Service unavailable" text={catalog.error} />;
  if (!catalog.data || !transport) return <ViewerMessage title="Loading…" text="" />;
  if (path.startsWith("/m/")) return <PublicMapRoute token={path.slice(3)} catalog={catalog.data} />;
  if (me === undefined) return <ViewerMessage title="Loading…" text="" />;
  if (me === null) return <SignIn catalog={catalog.data} transport={transport} onDone={(email) => setMe({ email })} />;
  const signOut = async () => {
    firstLists.current = null;
    await flush?.();
    await api("POST", "/auth/logout");
    setProject(null);
    setMe(null);
    navigate("/");
  };
  const bar = <AccountBar email={me.email} onSignOut={signOut} />;
  // The workspace is loaded on demand. If its files are gone (the site was updated since this page
  // loaded), the browser will not retry the import, so only a reload helps.
  if (projectId && workspace.error) {
    return <ViewerMessage title="Solvor GIS could not open the project" text="Part of the app could not be loaded, usually because it was updated. Reload the page to continue; your work is saved." action={{ label: "Reload", run: () => window.location.reload() }} />;
  }
  if (projectId && project?.id === projectId && workspace.data) {
    const { Workspace } = workspace.data;
    return (
      <Workspace
        key={project.id}
        transport={transport}
        catalog={catalog.data}
        project={project}
        topBarExtra={bar}
        onExit={async () => {
          await flush?.();
          setProject(null);
          navigate("/");
        }}
        registerFlush={(f) => setFlush(() => f)}
      />
    );
  }
  if (projectId) return <ViewerMessage title="Opening project…" text="" />;
  return (
    <ProjectPicker
      transport={transport}
      catalog={catalog.data}
      header={bar}
      onOpen={(p) => {
        setProject(p);
        navigate(`/p/${p.id}`);
      }}
    />
  );
}

declare const __APP_VERSION__: string;
setHostInfo({ host: "web", version: typeof __APP_VERSION__ === "string" ? __APP_VERSION__ : "0.2.0" });

const rootEl = document.getElementById("root");
if (!rootEl) throw new Error("missing #root element");
createRoot(rootEl).render(
  <StrictMode>
    <CrashGuard name="Solvor GIS" variant="screen">
      <App />
    </CrashGuard>
  </StrictMode>,
);
