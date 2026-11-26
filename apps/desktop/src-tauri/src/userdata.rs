//! Desktop adapter for Phase 2 user data: the same `solvor-workspace-data` operations as the
//! hosted API, against the project's own GeoPackage, plus offline package download/install,
//! package files and storage controls.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use serde_json::{Value, json};
use solvor_gis_engine::dataset::{DataSet, Resolved};
use solvor_workspace_data::{
    basemaps,
    blobs::Blobs,
    derive,
    edit::{self, EditRequest},
    export::{self, Format},
    import::{self, ImportOptions, NeedsCrs},
    model::{DatasetKind, LineageStep},
    net::{self, NetPolicy},
    package::{self, Manifest, PackageRequest, Packs},
    probe, query, raster,
    services::{self, RefreshState, ogcapi, rest, stac, tiles, wfs, wms},
    store::{FeatureStore, StoreError, gpkg::GpkgStore},
};
use tauri::{AppHandle, Emitter, http};

use crate::workspace::{CommandError, LocalWorkspace, percent_decode};

type Res<T> = Result<T, CommandError>;

pub struct UserData {
    pub root: PathBuf,
    pub blobs: Blobs,
    pub packs: Packs,
    pub offline: bool,
    downloads: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl UserData {
    pub fn new(root: PathBuf, offline: bool) -> Self {
        let blobs = Blobs::new(root.join("blobs").join("sha256"));
        let packs = Packs::new(root.join("packs"), blobs.clone());
        Self { root, blobs, packs, offline, downloads: Mutex::new(HashMap::new()) }
    }
    pub(crate) fn store(&self, project: &str) -> anyhow::Result<GpkgStore> {
        if project.is_empty() || !project.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            anyhow::bail!("invalid project id");
        }
        let dir = self.root.join("projects").join(project);
        if !dir.join("project.sqlite").exists() {
            anyhow::bail!("project {project} not found");
        }
        GpkgStore::open(dir.join("data.gpkg"))
    }
    pub(crate) fn uploads(&self) -> PathBuf {
        self.root.join("scratch").join("uploads")
    }
    pub(crate) fn policy(&self) -> anyhow::Result<NetPolicy> {
        if self.offline {
            anyhow::bail!(
                "working offline: network services are not available; use data on this device or an installed package"
            );
        }
        Ok(NetPolicy::default())
    }
    /// Raster blobs referenced by any project's datasets (kept by storage clean-up).
    fn raster_refs(&self) -> HashSet<String> {
        let mut out = HashSet::new();
        for e in std::fs::read_dir(self.root.join("projects")).into_iter().flatten().flatten() {
            let g = e.path().join("data.gpkg");
            if g.exists()
                && let Ok(s) = GpkgStore::open(&g)
            {
                for r in s.list().unwrap_or_default() {
                    if let Some(ri) = r.raster {
                        out.insert(ri.sha256);
                    }
                }
            }
        }
        out
    }
}

fn err(e: anyhow::Error) -> CommandError {
    let code = if matches!(e.downcast_ref::<StoreError>(), Some(StoreError::Conflict { .. })) {
        "conflict"
    } else if matches!(e.downcast_ref::<StoreError>(), Some(StoreError::NotFound(_))) {
        "not_found"
    } else if e.downcast_ref::<NeedsCrs>().is_some() {
        "invalid_crs"
    } else {
        let m = format!("{e:#}").to_ascii_lowercase();
        if m.contains("not a supported") || m.contains("not supported") || m.contains("no supported data") {
            "unsupported_format"
        } else if m.contains("working offline")
            || m.contains("could not connect")
            || m.contains("answered http")
            || m.contains("did not answer")
        {
            "upstream_unavailable"
        } else {
            "invalid_input"
        }
    };
    CommandError { code, message: format!("{e:#}") }
}

pub(crate) async fn run<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| CommandError { code: "internal", message: e.to_string() })?
        .map_err(err)
}

type U<'a> = tauri::State<'a, Arc<UserData>>;
type W<'a> = tauri::State<'a, Arc<LocalWorkspace>>;

fn val<T: serde::Serialize>(v: T) -> anyhow::Result<Value> {
    Ok(serde_json::to_value(v)?)
}

// ------------------------------------------------------------------ uploads, probing, import

/// Raw-body upload of one file (`x-name`, optional `x-upload` to add to an earlier upload).
#[tauri::command]
pub async fn ud_upload(ud: U<'_>, request: tauri::ipc::Request<'_>) -> Res<Value> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err(CommandError { code: "invalid_input", message: "expected a raw file body".into() });
    };
    let h = request.headers();
    let name = h.get("x-name").and_then(|v| v.to_str().ok()).map(percent_decode).unwrap_or_default();
    let upload =
        h.get("x-upload").and_then(|v| v.to_str().ok()).map(str::to_string).filter(|s| !s.is_empty());
    let bytes = bytes.clone();
    let dir_root = ud.uploads();
    run(move || {
        let safe: String = name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '(' | ')'))
            .collect();
        if safe.is_empty() || safe.starts_with('.') {
            anyhow::bail!("invalid file name");
        }
        let id = upload
            .filter(|u| u.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or_else(solvor_workspace_data::model::new_id);
        let dir = dir_root.join(&id);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(&safe), &bytes)?;
        Ok(json!({"uploadId": id, "file": safe, "bytes": bytes.len()}))
    })
    .await
}

#[tauri::command]
pub async fn ud_probe_upload(ud: U<'_>, upload_id: String) -> Res<Value> {
    let dir = ud.uploads().join(&upload_id);
    run(move || {
        if !upload_id.chars().all(|c| c.is_ascii_alphanumeric()) {
            anyhow::bail!("invalid upload id");
        }
        let files: Vec<PathBuf> =
            std::fs::read_dir(&dir)?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        let target = if files.len() == 1 { files[0].clone() } else { dir.clone() };
        val(json!({"uploadId": upload_id, "report": probe::probe(&target, &dir.join(".scratch"))?}))
    })
    .await
}

/// Probe files dropped from the operating system (paths), without copying single files.
#[tauri::command]
pub async fn ud_probe_paths(ud: U<'_>, paths: Vec<String>) -> Res<Value> {
    let root = ud.uploads();
    run(move || {
        if paths.is_empty() {
            anyhow::bail!("no files");
        }
        let id = solvor_workspace_data::model::new_id();
        let scratch = root.join(&id);
        let target = if paths.len() == 1 {
            PathBuf::from(&paths[0])
        } else {
            std::fs::create_dir_all(&scratch)?;
            for p in &paths {
                let src = PathBuf::from(p);
                let name = src.file_name().ok_or_else(|| anyhow::anyhow!("invalid path {p}"))?;
                if std::fs::hard_link(&src, scratch.join(name)).is_err() {
                    std::fs::copy(&src, scratch.join(name))?;
                }
            }
            scratch.clone()
        };
        val(json!({"uploadId": id, "report": probe::probe(&target, &scratch.join(".scratch"))?}))
    })
    .await
}

#[tauri::command]
pub async fn ud_import(ud: U<'_>, project_id: String, options: ImportOptions) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let st = ud.store(&project_id)?;
        let mut o = options;
        let src = o.key.rsplit_once('|').map(|(p, _)| probe::display_name(p)).unwrap_or_default();
        o.provenance.insert("source".into(), json!(src));
        o.provenance.insert("provider".into(), json!("local file"));
        val(import::import(&st, &ud.blobs, &o, true)?)
    })
    .await
}

#[tauri::command]
pub async fn ud_import_url(ud: U<'_>, project_id: String, url: String, options: ImportOptions) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let p = ud.policy()?;
        let rc = net::verify_ranges(&url, &p)?;
        if !rc.supports_ranges {
            anyhow::bail!(
                "{} does not answer byte-range requests; download the file and add it from disk",
                net::short(&url)
            );
        }
        let vsi = format!("/vsicurl/{url}");
        if options.key.is_empty() {
            return val(json!({"report": probe::probe_remote(&vsi)?, "rangeCheck": rc}));
        }
        if !options.key.starts_with(&vsi) {
            anyhow::bail!("the layer is not part of this address");
        }
        let st = ud.store(&project_id)?;
        let mut o = options;
        o.provenance.insert("url".into(), json!(url));
        o.provenance.insert("rangeRequests".into(), json!("verified (206 Partial Content)"));
        val(import::import(&st, &ud.blobs, &o, false)?)
    })
    .await
}

#[tauri::command]
pub async fn ud_copy_public(
    ud: U<'_>,
    ws: W<'_>,
    project_id: String,
    logical_id: String,
    name: Option<String>,
) -> Res<Value> {
    let ud = ud.inner().clone();
    let ds = ws
        .active_dataset()
        .ok_or_else(|| CommandError { code: "offline_coverage", message: "no data set".into() })?;
    run(move || {
        let st = ud.store(&project_id)?;
        let Resolved::Features { gpkg, layer } = ds.resolve(&logical_id)? else {
            anyhow::bail!("{logical_id} has no features to copy")
        };
        let title =
            ds.dataset(&logical_id).and_then(|d| d["title"].as_str()).unwrap_or(&logical_id).to_string();
        let opts = ImportOptions {
            key: format!("{}|{layer}", gpkg.to_string_lossy()),
            name: Some(name.unwrap_or(format!("{title} (working copy)"))),
            ..Default::default()
        };
        let r = import::import(&st, &ud.blobs, &opts, true)?;
        let rec = derive::mark_public_copy(&st, &r.dataset.id, &logical_id, ds.id(), ds.version())?;
        val(json!({"dataset": rec, "issues": r.issues}))
    })
    .await
}

// ------------------------------------------------------------------ datasets

macro_rules! with_store {
    ($ud:expr, $pid:expr, |$st:ident| $body:expr) => {{
        let ud = $ud.inner().clone();
        let pid = $pid;
        run(move || {
            let $st = ud.store(&pid)?;
            $body
        })
        .await
    }};
}

#[tauri::command]
pub async fn ud_list(ud: U<'_>, project_id: String) -> Res<Value> {
    with_store!(ud, project_id, |st| val(st.list()?))
}

#[tauri::command]
pub async fn ud_get(ud: U<'_>, project_id: String, id: String) -> Res<Value> {
    with_store!(ud, project_id, |st| val(st.get(&id)?))
}

#[tauri::command]
pub async fn ud_rename(ud: U<'_>, project_id: String, id: String, name: String) -> Res<Value> {
    with_store!(ud, project_id, |st| {
        let n = name.trim().to_string();
        if n.is_empty() || n.len() > 200 {
            anyhow::bail!("name must be 1–200 characters");
        }
        let mut r = st.get(&id)?;
        r.name = n;
        st.update_record(&r)?;
        val(st.get(&id)?)
    })
}

#[tauri::command]
pub async fn ud_delete(ud: U<'_>, project_id: String, id: String) -> Res<()> {
    with_store!(ud, project_id, |st| st.drop_dataset(&id))
}

#[tauri::command]
pub async fn ud_table(ud: U<'_>, project_id: String, id: String, request: query::TableRequest) -> Res<Value> {
    with_store!(ud, project_id, |st| {
        let rec = st.get(&id)?;
        val(query::table(&st, &rec, &request)?)
    })
}

#[tauri::command]
pub async fn ud_select(
    ud: U<'_>,
    project_id: String,
    id: String,
    request: query::SelectRequest,
) -> Res<Value> {
    with_store!(ud, project_id, |st| {
        let rec = st.get(&id)?;
        val(query::select(&st, &rec, &request)?)
    })
}

#[tauri::command]
pub async fn ud_edit(ud: U<'_>, project_id: String, id: String, request: EditRequest) -> Res<Value> {
    with_store!(ud, project_id, |st| val(edit::apply_edit(&st, &id, &request)?))
}

#[tauri::command]
pub async fn ud_undo(ud: U<'_>, project_id: String, id: String, base_revision: i64) -> Res<Value> {
    with_store!(ud, project_id, |st| val(edit::undo(&st, &id, base_revision)?))
}

#[tauri::command]
pub async fn ud_redo(ud: U<'_>, project_id: String, id: String, base_revision: i64) -> Res<Value> {
    with_store!(ud, project_id, |st| val(edit::redo(&st, &id, base_revision)?))
}

#[tauri::command]
pub async fn ud_history(ud: U<'_>, project_id: String, id: String) -> Res<Value> {
    with_store!(ud, project_id, |st| val(st.history(&id)?))
}

#[tauri::command]
pub async fn ud_validate(ud: U<'_>, project_id: String, id: String) -> Res<Value> {
    with_store!(ud, project_id, |st| val(edit::validate(&st, &id, None)?))
}

#[tauri::command]
pub async fn ud_reproject(
    ud: U<'_>,
    project_id: String,
    id: String,
    target: String,
    name: Option<String>,
) -> Res<Value> {
    with_store!(ud, project_id, |st| val(derive::reproject(&st, &id, &target, name)?))
}

/// Export to the user's Downloads folder (or `dir`).
#[tauri::command]
pub async fn ud_export(
    app: AppHandle,
    ud: U<'_>,
    project_id: String,
    id: String,
    format: Format,
    crs: Option<String>,
    dir: Option<String>,
) -> Res<Value> {
    let target = dir.map(PathBuf::from).unwrap_or_else(|| export_dir(&app));
    let ud = ud.inner().clone();
    run(move || {
        let st = ud.store(&project_id)?;
        val(export::export(&st, &ud.blobs, &id, format, &target, crs.as_deref())?)
    })
    .await
}

#[tauri::command]
pub async fn ud_refresh(ud: U<'_>, project_id: String, id: String) -> Res<Value> {
    let ud2 = ud.inner().clone();
    with_store!(ud, project_id, |st| val(services::refresh(&st, &id, &ud2.policy()?, chrono::Utc::now())?))
}

#[tauri::command]
pub async fn ud_refresh_due(ud: U<'_>, project_id: String) -> Res<Value> {
    let ud2 = ud.inner().clone();
    with_store!(ud, project_id, |st| {
        if ud2.offline {
            return val(Vec::<Value>::new());
        }
        val(services::refresh_due(&st, &ud2.policy()?, chrono::Utc::now())?)
    })
}

#[tauri::command]
pub async fn ud_schedule(ud: U<'_>, project_id: String, id: String, schedule: RefreshState) -> Res<Value> {
    with_store!(ud, project_id, |st| val(services::set_schedule(&st, &id, schedule)?))
}

// ------------------------------------------------------------------ services

#[tauri::command]
pub async fn svc_capabilities(ud: U<'_>, body: Value) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let p = ud.policy()?;
        let kind = body["kind"].as_str().unwrap_or("");
        let url = body["url"].as_str().ok_or_else(|| anyhow::anyhow!("url missing"))?;
        Ok(match kind {
            "wms" => val(wms::capabilities(url, &p)?)?,
            "wfs" => val(wfs::capabilities(url, &p)?)?,
            "ogcapi" => json!({"collections": ogcapi::collections(url, &p)?}),
            "rest" => val(rest::preview(url, &p)?)?,
            "tilejson" => tiles::tilejson(url, &p)?,
            "pmtiles" => tiles::pmtiles_remote(url, &p)?,
            "xyz" => tiles::xyz_raster(url, body["attribution"].as_str(), &p)?,
            "vectortiles" => tiles::xyz_vector(url, body["attribution"].as_str(), &p)?,
            k => anyhow::bail!("unknown service type '{k}'"),
        })
    })
    .await
}

fn live(mut v: Value) -> Value {
    const KEYS: &[&str] = &[
        "kind",
        "url",
        "tiles",
        "pmtiles",
        "layer",
        "style",
        "format",
        "version",
        "crs",
        "title",
        "tileSize",
        "minzoom",
        "maxzoom",
        "bounds",
        "attribution",
        "sourceLayer",
    ];
    if let Some(o) = v.as_object_mut() {
        o.retain(|k, val| KEYS.contains(&k.as_str()) && !val.is_null());
        if o.get("bounds").and_then(Value::as_array).is_some_and(|b| b.len() != 4) {
            o.remove("bounds");
        }
    }
    v
}

#[tauri::command]
pub async fn svc_add(ud: U<'_>, project_id: String, body: Value) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let p = ud.policy()?;
        let st = ud.store(&project_id)?;
        let kind = body["kind"].as_str().unwrap_or("");
        let url = body["url"].as_str().ok_or_else(|| anyhow::anyhow!("url missing"))?;
        let name = body["name"].as_str().map(str::to_string);
        let bbox: Option<[f64; 4]> = serde_json::from_value(body["bbox"].clone()).ok();
        Ok(match kind {
            "wms" => {
                let caps = wms::capabilities(url, &p)?;
                let layer = body["layer"].as_str().ok_or_else(|| anyhow::anyhow!("choose a WMS layer"))?;
                let src = wms::layer_source(&caps, layer, body["style"].as_str(), url)?;
                wms::check_getmap(&src, &p)?;
                json!({"source": live(src)})
            }
            "xyz" => json!({"source": live(tiles::xyz_raster(url, body["attribution"].as_str(), &p)?)}),
            "vectortiles" => json!({"source": live(tiles::xyz_vector(url, body["attribution"].as_str(), &p)?)}),
            "tilejson" => json!({"source": live(tiles::tilejson(url, &p)?)}),
            "pmtiles" => json!({"source": live(tiles::pmtiles_remote(url, &p)?)}),
            "wfs" => json!({"dataset": wfs::snapshot(&st, url, body["typeName"].as_str().ok_or_else(|| anyhow::anyhow!("choose a feature type"))?, name, bbox, &p)?}),
            "ogcapi" => json!({"dataset": ogcapi::snapshot(&st, url, body["collection"].as_str().ok_or_else(|| anyhow::anyhow!("choose a collection"))?, name, bbox, &p)?}),
            "rest" => json!({"dataset": rest::snapshot(&st, url, serde_json::from_value(body["mapping"].clone()).unwrap_or_default(), name, &p)?}),
            "stac" => json!({"dataset": stac::snapshot(&st, url, serde_json::from_value(body["query"].clone()).unwrap_or_default(), name, &p)?}),
            "ncei" | "openmeteo" => crate::eo::weather_snapshot(&st, &body, &p)?,
            k => anyhow::bail!("unknown service type '{k}'"),
        })
    })
    .await
}

#[tauri::command]
pub async fn svc_stac_search(ud: U<'_>, body: Value) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let p = ud.policy()?;
        let url = body["url"].as_str().ok_or_else(|| anyhow::anyhow!("url missing"))?;
        let q: stac::StacQuery = serde_json::from_value(body["query"].clone()).unwrap_or_default();
        let (items, pages) = stac::search(url, &q, &p)?;
        let footprints: Vec<Value> = items.iter().map(stac::footprint).collect();
        Ok(json!({"items": items, "footprints": footprints, "pages": pages}))
    })
    .await
}

// ------------------------------------------------------------------ packages and storage

#[tauri::command]
pub async fn pkg_estimate(ud: U<'_>, ws: W<'_>, project_id: String, request: PackageRequest) -> Res<Value> {
    let ud = ud.inner().clone();
    let ds = ws
        .active_dataset()
        .ok_or_else(|| CommandError { code: "offline_coverage", message: "no data set".into() })?;
    run(move || {
        let st = ud.store(&project_id)?;
        val(package::estimate(&ds, Some(&st), &request)?)
    })
    .await
}

/// Build a package from this device's data and save it as a single file (for another machine).
#[tauri::command]
pub async fn pkg_build_file(
    app: AppHandle,
    ud: U<'_>,
    ws: W<'_>,
    project_id: String,
    request: PackageRequest,
    dir: Option<String>,
) -> Res<Value> {
    let target = dir.map(PathBuf::from).unwrap_or_else(|| export_dir(&app));
    let ud = ud.inner().clone();
    let ds = ws
        .active_dataset()
        .ok_or_else(|| CommandError { code: "offline_coverage", message: "no data set".into() })?;
    run(move || {
        let st = ud.store(&project_id)?;
        // The basemap download (when asked for) needs a connection; without one it is refused.
        let p = if request.basemap.is_some() { Some(ud.policy()?) } else { None };
        let m = package::build_with(&ds, Some(&st), Some(&ud.blobs), &ud.blobs, &request, p.as_ref())?;
        std::fs::create_dir_all(&target)?;
        let safe: String =
            m.name.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).collect();
        let path = target.join(format!("{safe}.{}", solvor_workspace_data::package::PACKAGE_EXT));
        let bytes = package::write_container(&m, &ud.blobs, &path)?;
        Ok(json!({"path": path, "bytes": bytes, "manifest": m}))
    })
    .await
}

fn absolute(base: &str, rel: &str) -> String {
    if rel.starts_with("http://") || rel.starts_with("https://") {
        return rel.to_string();
    }
    match url::Url::parse(base).and_then(|b| b.join(rel)) {
        Ok(u) => u.to_string(),
        Err(_) => rel.to_string(),
    }
}

/// Where exports and package files go when the caller gives no folder: `SOLVOR_EXPORT_DIR`
/// (managed installs and automated tests) or Downloads/Solvor GIS exports.
pub(crate) fn export_dir(app: &AppHandle) -> PathBuf {
    use tauri::Manager;
    match std::env::var_os("SOLVOR_EXPORT_DIR") {
        Some(d) => PathBuf::from(d),
        None => app.path().download_dir().unwrap_or_else(|_| std::env::temp_dir()).join("Solvor GIS exports"),
    }
}

/// Fetch a package manifest from a package link (…/api/v1/packages/<token>).
#[tauri::command]
pub async fn pkg_fetch(ud: U<'_>, url: String) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let p = ud.policy()?;
        let (v, _) = net::get_json(&url, &p)?;
        let m: Manifest = serde_json::from_value(v["manifest"].clone())
            .map_err(|_| anyhow::anyhow!("this link is not a Solvor GIS package"))?;
        m.validate()?;
        let files = absolute(&url, v["filesBase"].as_str().unwrap_or(""));
        let have: u64 = m.entries.iter().filter(|e| ud.blobs.has(&e.sha256)).map(|e| e.bytes).sum();
        Ok(json!({"manifest": m, "filesBase": files, "alreadyOnDevice": have}))
    })
    .await
}

/// Start (or resume) a package download in the background. Progress: `pkg-progress` events;
/// completion: `pkg-done` (with the new project id) or `pkg-error`.
#[tauri::command]
pub async fn pkg_download(app: AppHandle, ud: U<'_>, url: String) -> Res<Value> {
    let ud = ud.inner().clone();
    let p = ud.policy().map_err(err)?;
    let (v, _) = run({
        let url = url.clone();
        let p = p.clone();
        move || net::get_json(&url, &p)
    })
    .await?;
    let m: Manifest = serde_json::from_value(v["manifest"].clone()).map_err(|_| CommandError {
        code: "invalid_input",
        message: "this link is not a Solvor GIS package".into(),
    })?;
    let files = absolute(&url, v["filesBase"].as_str().unwrap_or(""));
    let cancel = Arc::new(AtomicBool::new(false));
    ud.downloads.lock().expect("lock").insert(m.id.clone(), cancel.clone());
    let id = m.id.clone();
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut last = std::time::Instant::now();
        let res = package::download(&m, &files, &ud.blobs, &p, &cancel, &mut |pr| {
            if last.elapsed().as_millis() > 150 || pr.files_done == pr.files_total {
                last = std::time::Instant::now();
                let _ = app2.emit("pkg-progress", json!({"id": m.id, "name": m.name, "progress": pr}));
            }
        });
        ud.downloads.lock().expect("lock").remove(&m.id);
        match res {
            Ok(o) if o.complete => match install_as_project(&ud, &m, &url) {
                Ok(pid) => {
                    let _ = app2.emit("pkg-done", json!({"id": m.id, "projectId": pid, "outcome": o}));
                }
                Err(e) => {
                    let _ = app2.emit("pkg-error", json!({"id": m.id, "message": format!("{e:#}")}));
                }
            },
            Ok(o) => {
                let _ = app2.emit("pkg-paused", json!({"id": m.id, "outcome": o}));
            }
            Err(e) => {
                let _ = app2.emit("pkg-error", json!({"id": m.id, "message": format!("{e:#}")}));
            }
        }
    });
    Ok(json!({"id": id}))
}

#[tauri::command]
pub async fn pkg_pause(ud: U<'_>, id: String) -> Res<bool> {
    Ok(match ud.downloads.lock().expect("lock").get(&id) {
        Some(c) => {
            c.store(true, Ordering::SeqCst);
            true
        }
        None => false,
    })
}

/// Install a downloaded package and create a local project from it (user layers included).
fn install_as_project(ud: &UserData, m: &Manifest, source: &str) -> anyhow::Result<String> {
    if let Ok(p) = ud.packs.get(&m.id)
        && let Some(pid) = p.project_id
        && ud.root.join("projects").join(&pid).join("project.sqlite").exists()
    {
        return Ok(pid);
    }
    ud.packs.install(m, source, None)?;
    let store = solvor_project_store::local::LocalProjectStore::open(&ud.root)?;
    let mut doc = m.project.clone();
    if !doc.is_object() {
        anyhow::bail!("the package has no project");
    }
    doc["name"] = json!(format!("{} (offline)", doc["name"].as_str().unwrap_or(&m.name)));
    // Create first (to get the project folder), then import the user layers and re-point layers.
    let created = store.create(doc.clone())?;
    let pid = created.id.clone();
    let st = ud.store(&pid)?;
    let mut remap: HashMap<String, String> = HashMap::new();
    for ul in &m.user_layers {
        let e = m.entry(&ul.path).ok_or_else(|| anyhow::anyhow!("package entry {} missing", ul.path))?;
        let path = ud.blobs.path(&e.sha256)?;
        if ul.record.kind == DatasetKind::Raster {
            let mut rec = ul.record.clone();
            rec.lineage.push(LineageStep::new("package", json!({"package": m.name, "packageId": m.id})));
            st.register(&rec)?;
            remap.insert(rec.id.clone(), rec.id.clone());
            continue;
        }
        // Copy to a scratch name with a .gpkg extension so GDAL picks the driver.
        let tmp = ud.root.join("scratch").join(format!("{}.gpkg", ul.record.id));
        std::fs::create_dir_all(tmp.parent().expect("dir"))?;
        std::fs::copy(&path, &tmp)?;
        let rep = probe::probe(&tmp, &ud.root.join("scratch"))?;
        let key = rep
            .layers
            .first()
            .ok_or_else(|| anyhow::anyhow!("package layer {} is empty", ul.record.name))?
            .key
            .clone();
        let r = import::import(
            &st,
            &ud.blobs,
            &ImportOptions { key, name: Some(ul.record.name.clone()), ..Default::default() },
            true,
        )?;
        let mut rec = st.get(&r.dataset.id)?;
        let mut lineage = ul.record.lineage.clone();
        lineage.push(LineageStep::new(
            "package",
            json!({"package": m.name, "packageId": m.id, "originalId": ul.record.id}),
        ));
        rec.lineage = lineage;
        rec.source = ul.record.source.clone();
        st.update_record(&rec)?;
        let _ = std::fs::remove_file(&tmp);
        remap.insert(ul.record.id.clone(), rec.id.clone());
    }
    fn walk(nodes: &mut Value, remap: &HashMap<String, String>) {
        if let Some(a) = nodes.as_array_mut() {
            for n in a {
                if let Some(old) = n["source"]["userDatasetId"].as_str().map(str::to_string)
                    && let Some(new) = remap.get(&old)
                {
                    n["source"]["userDatasetId"] = json!(new);
                }
                if n.get("children").is_some() {
                    walk(&mut n["children"], remap);
                }
            }
        }
    }
    // Files of the package's basemap area go to the project's basemap folder.
    let bm_root = basemap_root(ud, &pid)?;
    for e in m.entries.iter().filter(|e| e.role == package::BASEMAP_ROLE) {
        let rest = e
            .path
            .strip_prefix("basemaps/")
            .ok_or_else(|| anyhow::anyhow!("package entry {} is not a basemap file", e.path))?;
        let (fid, rel) = rest
            .split_once('/')
            .ok_or_else(|| anyhow::anyhow!("package entry {} is not a basemap file", e.path))?;
        let dest = basemaps::file_path(&bm_root, fid, rel)?;
        std::fs::create_dir_all(dest.parent().expect("dir"))?;
        std::fs::copy(ud.blobs.path(&e.sha256)?, &dest)?;
    }
    let mut doc2 = created.document.clone();
    walk(&mut doc2["layerTree"], &remap);
    store.save(&pid, &doc2, created.revision)?;
    ud.packs.set_project(&m.id, &pid)?;
    Ok(pid)
}

#[tauri::command]
pub async fn pkg_list(ud: U<'_>) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || Ok(ud.packs.usage())).await
}

#[tauri::command]
pub async fn pkg_delete(ud: U<'_>, ws: W<'_>, id: String) -> Res<Value> {
    let ud = ud.inner().clone();
    ws.release_handles();
    run(move || {
        ud.packs.remove(&id)?;
        let (freed, files) = ud.packs.gc(&ud.raster_refs())?;
        Ok(json!({"freedBytes": freed, "files": files}))
    })
    .await
}

#[tauri::command]
pub async fn pkg_verify(ud: U<'_>, id: String) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || val(ud.packs.verify(&id)?)).await
}

/// Remove corrupt files and download them again from the package's source.
#[tauri::command]
pub async fn pkg_repair(app: AppHandle, ud: U<'_>, ws: W<'_>, id: String) -> Res<Value> {
    let ud2 = ud.inner().clone();
    ws.release_handles();
    let (bad, source) = run(move || {
        let p = ud2.packs.get(&id)?;
        Ok((ud2.packs.drop_corrupt(&id)?, p.source))
    })
    .await?;
    if bad.is_empty() {
        return Ok(json!({"repaired": 0}));
    }
    if !source.starts_with("http") {
        return Err(CommandError {
            code: "invalid_input",
            message: format!("{} damaged files; import the package file again to repair it", bad.len()),
        });
    }
    pkg_download(app, ud, source).await?;
    Ok(json!({"repairing": bad.len()}))
}

#[tauri::command]
pub async fn pkg_export(app: AppHandle, ud: U<'_>, id: String, dir: Option<String>) -> Res<Value> {
    let target = dir.map(PathBuf::from).unwrap_or_else(|| export_dir(&app));
    let ud = ud.inner().clone();
    run(move || {
        let p = ud.packs.get(&id)?;
        std::fs::create_dir_all(&target)?;
        let safe: String =
            p.manifest.name.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).collect();
        let path = target.join(format!("{safe}.{}", solvor_workspace_data::package::PACKAGE_EXT));
        let bytes = package::write_container(&p.manifest, &ud.blobs, &path)?;
        Ok(json!({"path": path, "bytes": bytes}))
    })
    .await
}

/// Import a `.sgispack` (or older `.solvorpack`; a path, or an earlier raw upload) and create a project from it.
#[tauri::command]
pub async fn pkg_import_file(ud: U<'_>, path: Option<String>, upload_id: Option<String>) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let file = match (path, upload_id) {
            (Some(p), _) => PathBuf::from(p),
            (None, Some(u)) => {
                let dir = ud.uploads().join(&u);
                std::fs::read_dir(&dir)?
                    .flatten()
                    .map(|e| e.path())
                    .find(|p| p.is_file())
                    .ok_or_else(|| anyhow::anyhow!("upload is empty"))?
            }
            _ => anyhow::bail!("choose a package file"),
        };
        let m = package::read_container(&file, &ud.blobs)?;
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let pid = install_as_project(&ud, &m, &format!("file:{name}"))?;
        Ok(json!({"projectId": pid, "manifest": m}))
    })
    .await
}

#[tauri::command]
pub async fn storage_info(ud: U<'_>) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let (bytes, files) = ud.blobs.usage();
        Ok(json!({"workspace": ud.root, "blobBytes": bytes, "blobFiles": files, "packages": ud.packs.usage(), "offline": ud.offline}))
    })
    .await
}

#[tauri::command]
pub async fn storage_cleanup(ud: U<'_>, ws: W<'_>) -> Res<Value> {
    let ud = ud.inner().clone();
    ws.release_handles();
    run(move || {
        let (freed, files) = ud.packs.gc(&ud.raster_refs())?;
        let _ = std::fs::remove_dir_all(ud.uploads());
        Ok(json!({"freedBytes": freed, "files": files}))
    })
    .await
}

// ------------------------------------------------------------------ basemap files

/// Basemap files of a project: `projects/<id>/basemaps/<fileId>/`.
pub(crate) fn basemap_root(ud: &UserData, project: &str) -> anyhow::Result<PathBuf> {
    if project.is_empty() || !project.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        anyhow::bail!("invalid project id");
    }
    let dir = ud.root.join("projects").join(project);
    if !dir.join("project.sqlite").exists() {
        anyhow::bail!("project {project} not found");
    }
    Ok(dir.join("basemaps"))
}

/// Store a PMTiles or MBTiles file from an earlier raw upload.
#[tauri::command]
pub async fn bm_import(ud: U<'_>, project_id: String, upload_id: String) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        if !upload_id.chars().all(|c| c.is_ascii_alphanumeric()) {
            anyhow::bail!("invalid upload id");
        }
        let root = basemap_root(&ud, &project_id)?;
        let dir = ud.uploads().join(&upload_id);
        let file = std::fs::read_dir(&dir)?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_file())
            .ok_or_else(|| anyhow::anyhow!("upload is empty"))?;
        let f = basemaps::import_file(&file, &root)?;
        let _ = std::fs::remove_dir_all(&dir);
        val(f)
    })
    .await
}

#[tauri::command]
pub async fn bm_list(ud: U<'_>, project_id: String) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || val(basemaps::list(&basemap_root(&ud, &project_id)?))).await
}

#[tauri::command]
pub async fn bm_remove(ud: U<'_>, ws: W<'_>, project_id: String, file_id: String) -> Res<Value> {
    let ud = ud.inner().clone();
    ws.release_handles();
    run(move || {
        basemaps::remove(&basemap_root(&ud, &project_id)?, &file_id)?;
        Ok(json!({"removed": file_id}))
    })
    .await
}

/// Download an area of an online basemap (progress: `basemap-progress` events).
#[tauri::command]
pub async fn bm_download(
    app: AppHandle,
    ud: U<'_>,
    project_id: String,
    request: basemaps::DownloadRequest,
) -> Res<Value> {
    let ud = ud.inner().clone();
    let p = ud.policy().map_err(err)?;
    let root = basemap_root(&ud, &project_id).map_err(err)?;
    let cancel = Arc::new(AtomicBool::new(false));
    let job = request.job_id.clone();
    ud.downloads.lock().expect("lock").insert(job.clone(), cancel.clone());
    let res = tauri::async_runtime::spawn_blocking({
        let ud = ud.clone();
        let app = app.clone();
        move || {
            let r = basemaps::download(&request, &root, &p, &cancel, &|pr| {
                let _ = app.emit("basemap-progress", &pr);
            });
            ud.downloads.lock().expect("lock").remove(&request.job_id);
            r
        }
    })
    .await
    .map_err(|e| CommandError { code: "internal", message: e.to_string() })?;
    match res {
        Ok(f) => val(f).map_err(err),
        Err(e) => {
            let _ = app.emit("basemap-progress", json!({"jobId": job, "state": "error", "doneTiles": 0, "totalTiles": 0, "bytes": 0, "message": format!("{e:#}")}));
            Err(err(e))
        }
    }
}

#[tauri::command]
pub async fn bm_cancel(ud: U<'_>, job_id: String) -> Res<Value> {
    if let Some(c) = ud.downloads.lock().expect("lock").get(&job_id) {
        c.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    Ok(json!({"cancelled": job_id}))
}

/// `basemaps/<project>/<fileId>/<file>`: tile archives with range requests, styles, fonts and sprites.
pub fn serve_basemap(ud: &UserData, rest: &str, range: Option<&str>) -> http::Response<Vec<u8>> {
    let rest = percent_decode(rest);
    let mut parts = rest.splitn(3, '/');
    let (pid, fid, file) =
        (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let path = match basemap_root(ud, pid).and_then(|root| basemaps::file_path(&root, fid, file)) {
        Ok(p) => p,
        Err(e) => return crate::text(400, &format!("{e:#}")),
    };
    let Ok(meta) = std::fs::metadata(&path) else { return crate::text(404, "not found") };
    let etag = format!(
        "{:x}-{:x}",
        meta.len(),
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0)
    );
    let mut r = crate::workspace::read_range(&path, meta.len(), &etag, range);
    let ct = match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "json" => "application/json",
        "png" => "image/png",
        "pbf" => "application/x-protobuf",
        _ => "application/octet-stream",
    };
    if let Ok(v) = http::HeaderValue::from_str(ct) {
        r.headers_mut().insert(http::header::CONTENT_TYPE, v);
    }
    r
}

// ------------------------------------------------------------------ protocol (map data)

/// `userdata/<project>/<id>.geojson` and `userdata/<project>/<id>/tiles/<z>/<x>/<y>.png`.
pub fn serve(ud: &UserData, rest: &str, query: Option<&str>) -> http::Response<Vec<u8>> {
    let parts: Vec<&str> = rest.split('/').collect();
    let respond = |status: u16, ct: &str, body: Vec<u8>| {
        crate::cors(http::Response::builder().status(status)).header("Content-Type", ct).body(body).unwrap()
    };
    match parts.as_slice() {
        [pid, file] if file.ends_with(".geojson") => {
            let id = file.trim_end_matches(".geojson");
            let bbox = query
                .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("bbox=")))
                .map(|b| b.split(',').filter_map(|v| v.parse::<f64>().ok()).collect::<Vec<_>>())
                .filter(|v| v.len() == 4)
                .map(|v| [v[0], v[1], v[2], v[3]]);
            let filter = query
                .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("filter=")))
                .map(percent_decode);
            match ud.store(pid).and_then(|st| {
                let rec = st.get(id)?;
                query::geojson(&st, &rec, bbox, filter.as_deref())
            }) {
                Ok(v) => respond(200, "application/geo+json", serde_json::to_vec(&v).unwrap_or_default()),
                Err(e) => respond(400, "text/plain", format!("{e:#}").into_bytes()),
            }
        }
        [pid, id, "tiles", z, x, y] => {
            let parsed = (z.parse::<u8>(), x.parse::<u32>(), y.trim_end_matches(".png").parse::<u32>());
            let (Ok(z), Ok(x), Ok(y)) = parsed else {
                return respond(400, "text/plain", b"bad tile".to_vec());
            };
            let q = |k: &str| {
                query
                    .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix(&format!("{k}=")[..])))
                    .map(percent_decode)
            };
            let style = raster::RenderStyle::parse(q("b").as_deref(), q("s").as_deref(), q("cm").as_deref());
            match ud.store(pid).and_then(|st| {
                let rec = st.get(id)?;
                let info = rec.raster.ok_or_else(|| anyhow::anyhow!("not a raster layer"))?;
                raster::render_tile_styled(&ud.blobs.path(&info.sha256)?, &info, z, x, y, &style)
            }) {
                Ok(Some(png)) => respond(200, "image/png", png),
                Ok(None) => respond(204, "image/png", vec![]),
                Err(e) => respond(400, "text/plain", format!("{e:#}").into_bytes()),
            }
        }
        [pid, id, "pixels.png"] => {
            let max = query
                .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("max=")))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(1024)
                .min(4096);
            match ud
                .store(pid)
                .and_then(|st| solvor_workspace_data::eo::pixel_preview(&st.get(id)?, &ud.blobs, max))
            {
                Ok((png, scale, size)) => crate::cors(http::Response::builder().status(200))
                    .header("Content-Type", "image/png")
                    .header("x-solvor-scale", scale.to_string())
                    .header("x-solvor-size", format!("{},{}", size[0], size[1]))
                    .header("Access-Control-Expose-Headers", "x-solvor-scale, x-solvor-size")
                    .body(png)
                    .unwrap(),
                Err(e) => respond(400, "text/plain", format!("{e:#}").into_bytes()),
            }
        }
        _ => respond(404, "text/plain", b"unknown user data path".to_vec()),
    }
}

/// An installed package as a data set, by its catalog id and version.
pub fn pack_dataset(ud: &UserData, id: &str, version: &str) -> Option<Arc<DataSet>> {
    let p = ud
        .packs
        .list()
        .into_iter()
        .find(|p| p.manifest.data_set["id"] == id && p.manifest.data_set["version"] == version)?;
    ud.packs.dataset(&p.manifest.id).ok().map(Arc::new)
}

/// The package bound to a project, if any.
pub fn project_pack(ud: &UserData, project_id: &str) -> Option<Arc<DataSet>> {
    let p = ud.packs.list().into_iter().find(|p| p.project_id.as_deref() == Some(project_id))?;
    ud.packs.dataset(&p.manifest.id).ok().map(Arc::new)
}
