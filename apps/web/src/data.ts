/** Hosted implementation of the user-data API (same-origin web API). */
import { HostError, type DatasetRecord, type JobRecord, type RecipeRecord, type ReplayResult, type ToolDef, type UserDataApi, rasterStyleQuery } from "@solvor/workspace-ui/shell";

async function call<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const res = await fetch(`/api/v1${path}`, {
    method,
    credentials: "same-origin",
    headers: { ...(body !== undefined ? { "Content-Type": "application/json" } : {}), ...(method !== "GET" ? { "X-Solvor-Request": "1" } : {}) },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal,
  });
  if (res.status === 204) return undefined as T;
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    const code = res.status === 409 ? "conflict" : (data.code ?? "internal");
    throw new HostError(code, data.message ?? res.statusText, data.action);
  }
  return data as T;
}

function download(blob: Blob, name: string) {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = name;
  document.body.appendChild(a);
  a.click();
  setTimeout(() => {
    URL.revokeObjectURL(a.href);
    a.remove();
  }, 1000);
}

export interface InitialWorkspaceLists {
  projectId: string;
  datasets?: DatasetRecord[] | null;
  jobs?: JobRecord[] | null;
}

export function hostedData(initial?: { current: InitialWorkspaceLists | null }): UserDataApi {
  const P = (pid: string) => `/projects/${encodeURIComponent(pid)}`;
  const firstList = (pid: string) => initial?.current?.projectId === pid ? initial.current : null;
  return {
    list: async (pid) => {
      const cached = firstList(pid);
      if (!cached?.datasets) return call("GET", `${P(pid)}/datasets`);
      const rows = cached.datasets;
      cached.datasets = null;
      return rows;
    },
    get: (pid, id) => call("GET", `${P(pid)}/datasets/${id}`),
    async upload(files) {
      const fd = new FormData();
      for (const f of files) fd.append("files", f, f.name);
      const res = await fetch("/api/v1/uploads", { method: "POST", credentials: "same-origin", headers: { "X-Solvor-Request": "1" }, body: fd });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) throw new HostError(data.code ?? "internal", data.message ?? res.statusText);
      return data;
    },
    import: (pid, uploadId, options) => call("POST", `${P(pid)}/datasets/import`, { uploadId, ...options }),
    probeUrl: (pid, url) => call("POST", `${P(pid)}/datasets/import-url`, { url, key: "" }).then((r) => r as never),
    importUrl: (pid, url, options) => call("POST", `${P(pid)}/datasets/import-url`, { url, ...options }),
    copyPublic: (pid, logicalId, name) => call("POST", `${P(pid)}/datasets/copy-public`, { logicalId, name }),
    rename: (pid, id, name) => call("PATCH", `${P(pid)}/datasets/${id}`, { name }),
    remove: (pid, id) => call("DELETE", `${P(pid)}/datasets/${id}`),
    geojsonUrl: (pid, id, rev, filter) =>
      `${window.location.origin}/api/v1${P(pid)}/datasets/${id}/geojson?rev=${rev}${filter ? `&filter=${encodeURIComponent(filter)}` : ""}`,
    tileUrl: (pid, id, rev, style) => `${window.location.origin}/api/v1${P(pid)}/datasets/${id}/tiles/{z}/{x}/{y}.png?rev=${rev}${rasterStyleQuery(style)}`,
    table: (pid, id, req) => call("POST", `${P(pid)}/datasets/${id}/table`, req),
    select: (pid, id, req) => call("POST", `${P(pid)}/datasets/${id}/select`, req),
    edit: (pid, id, req) => call("POST", `${P(pid)}/datasets/${id}/edit`, req),
    undo: (pid, id, baseRevision) => call("POST", `${P(pid)}/datasets/${id}/undo`, { baseRevision }),
    redo: (pid, id, baseRevision) => call("POST", `${P(pid)}/datasets/${id}/redo`, { baseRevision }),
    history: (pid, id) => call("GET", `${P(pid)}/datasets/${id}/history`),
    validate: (pid, id) => call("POST", `${P(pid)}/datasets/${id}/validate`, {}),
    reproject: (pid, id, target, name) => call("POST", `${P(pid)}/datasets/${id}/reproject`, { target, name }),
    async exportLayer(pid, id, format, crs) {
      const res = await fetch(`/api/v1${P(pid)}/datasets/${id}/export`, {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json", "X-Solvor-Request": "1" },
        body: JSON.stringify({ format, crs }),
      });
      if (!res.ok) {
        const data = await res.json().catch(() => ({}));
        throw new HostError(data.code ?? "internal", data.message ?? res.statusText);
      }
      const disp = res.headers.get("Content-Disposition") ?? "";
      const name = /filename="([^"]+)"/.exec(disp)?.[1] ?? `export.${format}`;
      download(await res.blob(), name);
      return { message: `Downloaded ${name}` };
    },
    refresh: (pid, id) => call("POST", `${P(pid)}/datasets/${id}/refresh`, {}),
    refreshDue: (pid) => call("POST", `${P(pid)}/refresh-due`, {}),
    schedule: (pid, id, s) => call("POST", `${P(pid)}/datasets/${id}/schedule`, s),
    capabilities: (kind, url) => call("POST", "/services/capabilities", { kind, url }),
    addService: (pid, body) => call("POST", `${P(pid)}/services`, body),
    stacSearch: (url, query) => call("POST", "/services/stac/search", { url, query }),
    estimate: (pid, req) => call("POST", `${P(pid)}/packages/estimate`, req),
    jobs: {
      tools: async () => (await call<{ tools: ToolDef[] }>("GET", "/tools")).tools,
      submit: (pid, body) => call("POST", `${P(pid)}/jobs`, body),
      list: async (pid, limit) => {
        const cached = limit === 60 ? firstList(pid) : null;
        if (!cached?.jobs) return (await call<{ jobs: JobRecord[] }>("GET", `${P(pid)}/jobs?limit=${limit ?? 50}`)).jobs;
        const rows = cached.jobs;
        cached.jobs = null;
        return rows;
      },
      get: (id) => call("GET", `/jobs/${encodeURIComponent(id)}`),
      cancel: (id) => call("POST", `/jobs/${encodeURIComponent(id)}/cancel`),
      retry: (id) => call("POST", `/jobs/${encodeURIComponent(id)}/retry`),
      recipes: async (pid) => (await call<{ recipes: RecipeRecord[] }>("GET", `${P(pid)}/recipes`)).recipes,
      saveRecipe: (pid, name, chainId) => call("POST", `${P(pid)}/recipes`, { name, chainId }),
      async replay(id, resolutions): Promise<ReplayResult> {
        const res = await fetch(`/api/v1/recipes/${encodeURIComponent(id)}/replay`, {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/json", "X-Solvor-Request": "1" },
          body: JSON.stringify({ resolutions: resolutions ?? {} }),
        });
        const data = await res.json().catch(() => ({}));
        // 409 with `unresolved`: inputs that need a decision before the recipe can run.
        if (res.status === 409 && Array.isArray(data.unresolved)) return { unresolved: data.unresolved };
        if (!res.ok) throw new HostError(data.code ?? "internal", data.message ?? res.statusText, data.action);
        return data as ReplayResult;
      },
      deleteRecipe: (id) => call("DELETE", `/recipes/${encodeURIComponent(id)}`),
    },
    eo: {
      value: (pid, id, lon, lat) => call("GET", `${P(pid)}/datasets/${id}/value?lon=${lon}&lat=${lat}`),
      setTime: (pid, id, time) => call("PUT", `${P(pid)}/datasets/${id}/time`, { time }),
      pixelsUrl: (pid, id, max) => `${window.location.origin}/api/v1${P(pid)}/datasets/${id}/pixels.png?max=${max}`,
      materialize: (pid, body) => call("POST", `${P(pid)}/stac/materialize`, body),
      elevationForArea: (pid, body) => call("POST", `${P(pid)}/eo/elevation`, body),
      offline: (pid, body) => call("POST", `${P(pid)}/stac/offline`, body),
      async importGhcn(pid, file, station, name) {
        const fd = new FormData();
        fd.append("files", file, file.name);
        const res = await fetch("/api/v1/uploads", { method: "POST", credentials: "same-origin", headers: { "X-Solvor-Request": "1" }, body: fd });
        const up = await res.json().catch(() => ({}));
        if (!res.ok) throw new HostError(up.code ?? "internal", up.message ?? res.statusText);
        return call("POST", `${P(pid)}/weather/ghcn`, { uploadId: up.uploadId, file: up.files?.[0] ?? file.name, station, name });
      },
      georefFit: (gcps, gcpCrs, order) => call("POST", "/georef/fit", { gcps, gcpCrs, order }),
      terrainSources: async (pid) => (await call<{ sources: never[] }>("GET", `${P(pid)}/elevation/sources`)).sources,
      profile: (pid, req) => call("POST", `${P(pid)}/elevation/profile`, req),
      terrainTileUrl: (pid, source) => `${window.location.origin}/api/v1${P(pid)}/elevation/terrain/${encodeURIComponent(source)}/{z}/{x}/{y}.png`,
    },
    location: {
      info: (pid) => call("GET", `${P(pid)}/location/info`),
      search: (pid, q, signal) => {
        const u = new URLSearchParams({ q: q.q });
        if (q.near) u.set("near", `${q.near[0]},${q.near[1]}`);
        if (q.limit) u.set("limit", String(q.limit));
        if (q.kinds?.length) u.set("kinds", q.kinds.join(","));
        if (q.radiusM) u.set("radiusM", String(q.radiusM));
        return call("GET", `${P(pid)}/location/search?${u.toString()}`, undefined, signal);
      },
      reverse: (pid, q) => {
        const u = new URLSearchParams({ lon: String(q.lon), lat: String(q.lat) });
        for (const k of ["category", "radiusM", "limit", "units", "by", "mode", "objective"] as const) {
          const v = q[k];
          if (v !== undefined && v !== null) u.set(k, String(v));
        }
        if (q.kinds?.length) u.set("kinds", q.kinds.join(","));
        return call("GET", `${P(pid)}/location/reverse?${u.toString()}`);
      },
      coordinates: (text, datum, signal) => call("POST", "/location/coordinates", { text, datum: datum ?? "wgs84" }, signal),
      route: (pid, req) => call("POST", `${P(pid)}/routing/route`, req),
      optimize: (pid, req) => call("POST", `${P(pid)}/routing/optimize`, req),
    },
    basemaps: {
      fileUrl: (pid, fid, file) => `${window.location.origin}/api/v1${P(pid)}/basemaps/${fid}/${file}`,
      async importFile(pid, file) {
        const fd = new FormData();
        fd.append("files", file, file.name);
        const res = await fetch("/api/v1/uploads?probe=false", { method: "POST", credentials: "same-origin", headers: { "X-Solvor-Request": "1" }, body: fd });
        const up = await res.json().catch(() => ({}));
        if (!res.ok) throw new HostError(up.code ?? "internal", up.message ?? res.statusText);
        return call("POST", `${P(pid)}/basemaps/import`, { uploadId: up.uploadId });
      },
      remove: async (pid, fid) => {
        await call("DELETE", `${P(pid)}/basemaps/${fid}`);
      },
    },
    cartography: {
      summary: (pid, source, field, opts) => call("POST", `${P(pid)}/cartography/summary`, { source, field, filter: opts?.filter ?? [], normalizeBy: opts?.normalizeBy }),
      aggregate: (pid, source, req) => call("POST", `${P(pid)}/cartography/aggregate`, { source, ...req }),
      preview: (pid, lid, dpi, document, basemap) => call("POST", `${P(pid)}/layouts/${encodeURIComponent(lid)}/preview`, { dpi, document, basemap: basemap ?? null }),
      async exportLayout(pid, lid, req, document, basemap) {
        const res = await fetch(`/api/v1${P(pid)}/layouts/${encodeURIComponent(lid)}/export`, {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/json", "X-Solvor-Request": "1" },
          body: JSON.stringify({ ...req, document, basemap: basemap ?? null }),
        });
        if (!res.ok) {
          const data = await res.json().catch(() => ({}));
          throw new HostError(data.code ?? "internal", data.message ?? res.statusText, data.action);
        }
        const disp = res.headers.get("Content-Disposition") ?? "";
        const fileName = /filename="([^"]+)"/.exec(disp)?.[1] ?? `map.${req.format}`;
        let meta: { digest?: string; width?: number; height?: number };
        try {
          meta = JSON.parse(res.headers.get("X-Solvor-Export") ?? "{}");
        } catch {
          meta = {};
        }
        download(await res.blob(), fileName);
        return { message: `Downloaded ${fileName}`, fileName, ...meta };
      },
      async saveFile(name, mime, text) {
        download(new Blob([text], { type: mime }), name);
        return { message: `Downloaded ${name}` };
      },
    },
    buildPackage: (pid, req) => call("POST", `${P(pid)}/packages`, req),
    listPackages: (pid) => call("GET", `${P(pid)}/packages`),
  };
}
