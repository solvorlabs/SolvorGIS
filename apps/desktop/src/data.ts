/** Desktop implementation of the Phase 2 user-data API (Tauri commands + local protocol). */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { type BasemapProgress, HostError, type JobRecord, type PackageProgress, type RecipeRecord, type ToolDef, type UserDataApi, rasterStyleQuery } from "@solvor/workspace-ui";

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    const err = e as { code?: string; message?: string };
    throw new HostError(err?.code ?? "internal", err?.message ?? String(e));
  }
}

async function uploadFiles(files: File[]): Promise<string> {
  let uploadId = "";
  for (const f of files) {
    const bytes = new Uint8Array(await f.arrayBuffer());
    const r = await invoke<{ uploadId: string }>("ud_upload", bytes, { headers: { "x-name": encodeURIComponent(f.name), "x-upload": uploadId } }).catch((e: { code?: string; message?: string }) => {
      throw new HostError(e?.code ?? "internal", e?.message ?? String(e));
    });
    uploadId = r.uploadId;
  }
  return uploadId;
}

export function localData(base: string): UserDataApi {
  return {
    list: (projectId) => call("ud_list", { projectId }),
    get: (projectId, id) => call("ud_get", { projectId, id }),
    async upload(files) {
      const uploadId = await uploadFiles(files);
      return call("ud_probe_upload", { uploadId });
    },
    probePaths: (paths) => call("ud_probe_paths", { paths }),
    import: (projectId, _uploadId, options) => call("ud_import", { projectId, options }),
    probeUrl: (projectId, url) => call("ud_import_url", { projectId, url, options: { key: "" } }),
    importUrl: (projectId, url, options) => call("ud_import_url", { projectId, url, options }),
    copyPublic: (projectId, logicalId, name) => call("ud_copy_public", { projectId, logicalId, name: name ?? null }),
    rename: (projectId, id, name) => call("ud_rename", { projectId, id, name }),
    remove: (projectId, id) => call("ud_delete", { projectId, id }),
    geojsonUrl: (projectId, id, rev, filter) => `${base}/userdata/${projectId}/${id}.geojson?rev=${rev}${filter ? `&filter=${encodeURIComponent(filter)}` : ""}`,
    tileUrl: (projectId, id, rev, style) => `${base}/userdata/${projectId}/${id}/tiles/{z}/{x}/{y}.png?rev=${rev}${rasterStyleQuery(style)}`,
    table: (projectId, id, request) => call("ud_table", { projectId, id, request }),
    select: (projectId, id, request) => call("ud_select", { projectId, id, request }),
    edit: (projectId, id, request) => call("ud_edit", { projectId, id, request }),
    undo: (projectId, id, baseRevision) => call("ud_undo", { projectId, id, baseRevision }),
    redo: (projectId, id, baseRevision) => call("ud_redo", { projectId, id, baseRevision }),
    history: (projectId, id) => call("ud_history", { projectId, id }),
    validate: (projectId, id) => call("ud_validate", { projectId, id }),
    reproject: (projectId, id, target, name) => call("ud_reproject", { projectId, id, target, name: name ?? null }),
    async exportLayer(projectId, id, format, crs) {
      const r = await call<{ path: string; fileName: string; warnings: string[] }>("ud_export", { projectId, id, format, crs: crs ?? null, dir: null });
      return { message: `Saved ${r.path}${r.warnings.length ? ` (${r.warnings.join("; ")})` : ""}`, path: r.path };
    },
    refresh: (projectId, id) => call("ud_refresh", { projectId, id }),
    refreshDue: (projectId) => call("ud_refresh_due", { projectId }),
    schedule: (projectId, id, schedule) => call("ud_schedule", { projectId, id, schedule }),
    capabilities: (kind, url) => call("svc_capabilities", { body: { kind, url } }),
    addService: (projectId, body) => call("svc_add", { projectId, body }),
    stacSearch: (url, query) => call("svc_stac_search", { body: { url, query } }),
    estimate: (projectId, request) => call("pkg_estimate", { projectId, request }),
    jobs: {
      tools: async () => (await call<{ tools: ToolDef[] }>("jobs_tools")).tools,
      submit: (projectId, body) => call("jobs_submit", { projectId, body }),
      list: async (projectId, limit) => (await call<{ jobs: JobRecord[] }>("jobs_list", { projectId, limit: limit ?? null })).jobs,
      get: (id) => call("jobs_get", { id }),
      cancel: (id) => call("jobs_cancel", { id }),
      retry: (id) => call("jobs_retry", { id }),
      recipes: async (projectId) => (await call<{ recipes: RecipeRecord[] }>("recipes_list", { projectId })).recipes,
      saveRecipe: (projectId, name, chainId) => call("recipes_save", { projectId, name, chainId }),
      replay: (id, resolutions) => call("recipes_replay", { id, resolutions: resolutions ?? null }),
      deleteRecipe: async (id) => {
        await call("recipes_delete", { id });
      },
    },
    eo: {
      value: (projectId, id, lon, lat) => call("eo_value", { projectId, id, lon, lat }),
      setTime: (projectId, id, time) => call("eo_set_time", { projectId, id, time }),
      pixelsUrl: (projectId, id, max) => `${base}/userdata/${projectId}/${id}/pixels.png?max=${max}`,
      materialize: (projectId, body) => call("eo_materialize", { projectId, body }),
      elevationForArea: (projectId, body) => call("eo_elevation", { projectId, body }),
      offline: (projectId, body) => call("eo_offline", { projectId, body }),
      async importGhcn(projectId, file, station, name) {
        const uploadId = await uploadFiles([file]);
        return call("eo_ghcn", { projectId, body: { uploadId, file: file.name, station, name: name ?? null } });
      },
      georefFit: (gcps, gcpCrs, order) => call("georef_fit", { body: { gcps, gcpCrs, order: order ?? null } }),
      terrainSources: async (projectId) => (await call<{ sources: never[] }>("terrain_sources", { projectId })).sources,
      profile: (projectId, body) => call("terrain_profile", { projectId, body }),
      terrainTileUrl: (projectId, source) => `${base}/terrain/${projectId || "-"}/${encodeURIComponent(source)}/{z}/{x}/{y}.png`,
    },
    location: {
      info: () => call("location_info"),
      search: (_projectId, q) => call("location_search", { body: q }),
      reverse: (_projectId, q) => call("location_reverse", { body: q }),
      coordinates: (text, datum) => call("location_coordinates", { body: { text, datum: datum ?? "wgs84" } }),
      route: (_projectId, req) => call("routing_route", { body: req }),
      optimize: (_projectId, req) => call("routing_optimize", { body: req }),
    },
    cartography: {
      summary: (projectId, source, field, opts) => call("carto_summary", { projectId, request: { source, field, filter: opts?.filter ?? [], normalizeBy: opts?.normalizeBy ?? null } }),
      aggregate: (projectId, source, req) => call("carto_aggregate", { projectId, request: { source, ...req } }),
      preview: (projectId, layoutId, dpi, document, basemap) => call("layout_preview", { projectId, layoutId, dpi, document: document ?? null, basemap: basemap ?? null }),
      async exportLayout(projectId, layoutId, request, document, basemap) {
        const r = await call<{ path: string; fileName: string; sceneDigest: string; width?: number; height?: number }>("layout_export", { projectId, layoutId, request, document: document ?? null, dir: null, basemap: basemap ?? null });
        return { message: `Saved ${r.path}`, path: r.path, fileName: r.fileName, digest: r.sceneDigest, width: r.width, height: r.height };
      },
      async saveFile(name, _mime, text) {
        const r = await call<{ path: string }>("save_export_file", { name, text, dir: null });
        return { message: `Saved ${r.path}`, path: r.path };
      },
    },
    basemaps: {
      fileUrl: (projectId, fileId, file) => `${base}/basemaps/${projectId}/${fileId}/${file}`,
      async importFile(projectId, file) {
        const uploadId = await uploadFiles([file]);
        return call("bm_import", { projectId, uploadId });
      },
      remove: async (projectId, fileId) => {
        await call("bm_remove", { projectId, fileId });
      },
      download: (projectId, request) => call("bm_download", { projectId, request }),
      cancel: async (jobId) => {
        await call("bm_cancel", { jobId });
      },
      onProgress(cb) {
        const off = listen<BasemapProgress>("basemap-progress", (e) => cb(e.payload));
        return () => void off.then((f) => f());
      },
    },
    tools: {
      list: () => call("tools_list"),
      async importFile(file) {
        const uploadId = await uploadFiles([file]);
        return call("tools_install", { path: null, uploadId });
      },
    },
    packages: {
      fetch: (url) => call("pkg_fetch", { url }),
      download: (url) => call("pkg_download", { url }),
      pause: (id) => call("pkg_pause", { id }),
      list: () => call("pkg_list"),
      remove: (id) => call("pkg_delete", { id }),
      verify: (id) => call("pkg_verify", { id }),
      repair: (id) => call("pkg_repair", { id }),
      exportFile: (id) => call("pkg_export", { id, dir: null }),
      async importFile(file) {
        const uploadId = await uploadFiles([file]);
        return call("pkg_import_file", { path: null, uploadId });
      },
      buildFile: (projectId, request) => call("pkg_build_file", { projectId, request, dir: null }),
      storage: () => call("storage_info"),
      cleanup: () => call("storage_cleanup"),
      onProgress(cb) {
        const offs: Array<Promise<() => void>> = [];
        offs.push(
          listen<{ id: string; name: string; progress: { doneBytes: number; totalBytes: number; filesDone: number; filesTotal: number } }>("pkg-progress", (e) =>
            cb({ id: e.payload.id, name: e.payload.name, ...e.payload.progress, state: "downloading" } as PackageProgress),
          ),
        );
        offs.push(
          listen<{ id: string; projectId: string; outcome: { resumedFromBytes: number; reusedBytes: number; downloadedBytes: number; totalBytes: number } }>("pkg-done", (e) =>
            cb({
              id: e.payload.id,
              projectId: e.payload.projectId,
              state: "done",
              doneBytes: e.payload.outcome.totalBytes,
              totalBytes: e.payload.outcome.totalBytes,
              resumedFromBytes: e.payload.outcome.resumedFromBytes,
              reusedBytes: e.payload.outcome.reusedBytes,
            } as PackageProgress),
          ),
        );
        offs.push(listen<{ id: string }>("pkg-paused", (e) => cb({ id: e.payload.id, state: "paused" } as PackageProgress)));
        offs.push(listen<{ id: string; message: string }>("pkg-error", (e) => cb({ id: e.payload.id, state: "error", message: e.payload.message } as PackageProgress)));
        return () => {
          for (const o of offs) void o.then((u) => u());
        };
      },
    },
  };
}
