//! Hosted adapter for user data: uploads, import, attribute table, editing, filters,
//! reprojection, export, services, refresh and offline packages. Every operation runs the shared
//! `solvor-workspace-data` code against an owner- and project-scoped PostGIS store.

use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path as FsPath, PathBuf},
};

use axum::{
    Json,
    body::Body,
    extract::{Multipart, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use solvor_gis_engine::dataset::Resolved;
use solvor_workspace_data::{
    blobs::Blobs,
    derive,
    edit::{self, EditRequest},
    export::{self, Format},
    import::{self, ImportOptions, NeedsCrs},
    net::{self, NetPolicy},
    package::{self, PackageRequest},
    probe, query, raster,
    services::{self, RefreshState, ogcapi, rest, stac, tiles, wfs, wms},
    store::{FeatureStore, StoreError, pg::PgStore},
};

use crate::{
    Shared,
    auth::AuthUser,
    data::parse_range,
    error::{ApiError, ApiResult},
};

pub const MAX_UPLOAD_BYTES: u64 = 512 << 20;
pub const MAX_UPLOAD_FILES: usize = 64;

pub(crate) fn classify(e: anyhow::Error) -> ApiError {
    if let Some(StoreError::Conflict { .. }) = e.downcast_ref::<StoreError>() {
        return ApiError::new(StatusCode::CONFLICT, "invalid_input", format!("{e:#}"))
            .action("Reload the layer and try again.");
    }
    if let Some(StoreError::NotFound(_)) = e.downcast_ref::<StoreError>() {
        return ApiError::not_found();
    }
    if e.downcast_ref::<NeedsCrs>().is_some() {
        return ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_crs", format!("{e:#}"))
            .action("Choose the coordinate reference system, for example EPSG:28992.");
    }
    let msg = format!("{e:#}");
    let lower = msg.to_ascii_lowercase();
    if lower.contains("not a supported")
        || lower.contains("not supported")
        || lower.contains("no supported data")
        || lower.contains("could not be read")
    {
        return ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "unsupported_format", msg);
    }
    if lower.contains("could not connect")
        || lower.contains("did not answer")
        || lower.contains("answered http")
        || lower.contains("private or local network")
    {
        return ApiError::new(StatusCode::BAD_GATEWAY, "upstream_unavailable", msg);
    }
    if lower.contains("web mercator")
        || lower.contains("coordinate reference system")
        || lower.contains("crs") && lower.contains("unknown")
    {
        return ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_crs", msg);
    }
    if lower.contains("invalid geometry") {
        return ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_geometry", msg);
    }
    ApiError::bad_request(msg)
}

pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(ApiError::internal)?.map_err(classify)
}

pub(crate) async fn owned(state: &Shared, user: &AuthUser, pid: &str) -> ApiResult<()> {
    let ok: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM projects WHERE id = $1 AND owner_id = $2")
        .bind(pid)
        .bind(&user.id)
        .fetch_optional(&state.db)
        .await?;
    ok.map(|_| ()).ok_or_else(ApiError::not_found)
}

pub(crate) fn store(state: &Shared, user: &AuthUser, pid: &str) -> PgStore {
    PgStore::new(state.db.clone(), tokio::runtime::Handle::current(), &user.id, Some(pid))
}

pub(crate) fn files_root(state: &Shared) -> anyhow::Result<PathBuf> {
    let r = state.config.files_root()?;
    std::fs::create_dir_all(&r)?;
    Ok(r)
}

pub(crate) fn blobs(state: &Shared) -> anyhow::Result<Blobs> {
    Ok(Blobs::new(files_root(state)?.join("blobs")))
}

fn package_blobs(state: &Shared) -> anyhow::Result<Blobs> {
    Ok(Blobs::new(files_root(state)?.join("package-blobs")))
}

pub fn policy(state: &Shared) -> NetPolicy {
    NetPolicy::hosted(state.config.services.allow_private_hosts)
}

pub(crate) fn upload_dir(state: &Shared, user: &AuthUser, upload: &str) -> anyhow::Result<PathBuf> {
    if upload.is_empty() || !upload.chars().all(|c| c.is_ascii_alphanumeric()) {
        anyhow::bail!("invalid upload id");
    }
    Ok(files_root(state)?.join("uploads").join(&user.id).join(upload))
}

/// Refuse a new dataset when the user is at their dataset limit.
pub(crate) async fn check_dataset_quota(state: &Shared, user: &AuthUser) -> ApiResult<()> {
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM solvor_datasets WHERE owner_id = $1")
        .bind(&user.id)
        .fetch_one(&state.db)
        .await?;
    let max = state.config.quotas.datasets_per_user;
    if n >= max {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "quota_exceeded",
            format!("your account has {n} layers, the limit of {max}"),
        )
        .action("Remove layers you no longer need, then try again."));
    }
    Ok(())
}

fn dir_bytes(p: &FsPath) -> u64 {
    let mut n = 0;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(_) => n += e.metadata().map(|m| m.len()).unwrap_or(0),
                Err(_) => {}
            }
        }
    }
    n
}

pub(crate) fn safe_file_name(n: &str) -> Option<String> {
    let base = n.rsplit(['/', '\\']).next()?.trim();
    let s: String = base
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '(' | ')'))
        .collect();
    (!s.is_empty() && !s.starts_with('.') && s.len() <= 200).then_some(s)
}

/// The key's path must stay inside this user's upload directory.
fn check_key(key: &str, dir: &FsPath) -> anyhow::Result<()> {
    let (path, _) = key.rsplit_once('|').ok_or_else(|| anyhow::anyhow!("invalid layer key"))?;
    let norm = |s: &str| s.replace('\\', "/").to_ascii_lowercase();
    let p = norm(path.strip_prefix("/vsizip/").unwrap_or(path));
    let d = norm(&dir.to_string_lossy());
    if !(p == d || p.starts_with(&(d.clone() + "/"))) || p.contains("/../") {
        anyhow::bail!("the layer is not part of this upload");
    }
    Ok(())
}

// ------------------------------------------------------------------ uploads and import

#[derive(Deserialize, Default)]
pub struct UploadQuery {
    /// `false` stores the files without reading them as GIS data (basemap tile files).
    #[serde(default)]
    pub probe: Option<bool>,
}

pub async fn upload(
    State(state): State<Shared>,
    user: AuthUser,
    Query(q): Query<UploadQuery>,
    mut mp: Multipart,
) -> ApiResult<Json<Value>> {
    let id = solvor_workspace_data::model::new_id();
    let dir = upload_dir(&state, &user, &id).map_err(classify)?;
    // Per-user upload space: what this user's earlier uploads still take, plus this one.
    let mine = dir.parent().map(|p| p.to_path_buf());
    let used = match mine {
        Some(p) => tokio::task::spawn_blocking(move || dir_bytes(&p)).await.unwrap_or(0),
        None => 0,
    };
    let quota = state.config.quotas.uploads_mb_per_user << 20;
    tokio::fs::create_dir_all(&dir).await.map_err(ApiError::internal)?;
    let mut total = 0u64;
    let mut files = Vec::new();
    while let Some(mut field) = mp.next_field().await.map_err(|e| ApiError::bad_request(e.to_string()))? {
        let Some(name) = field.file_name().and_then(safe_file_name) else { continue };
        if files.len() >= MAX_UPLOAD_FILES {
            return Err(ApiError::bad_request(format!("at most {MAX_UPLOAD_FILES} files per upload")));
        }
        let path = dir.join(&name);
        let mut out = tokio::fs::File::create(&path).await.map_err(ApiError::internal)?;
        while let Some(chunk) = field.chunk().await.map_err(|e| ApiError::bad_request(e.to_string()))? {
            total += chunk.len() as u64;
            if used + total > quota {
                let _ = tokio::fs::remove_dir_all(&dir).await;
                return Err(ApiError::new(
                    StatusCode::INSUFFICIENT_STORAGE,
                    "quota_exceeded",
                    format!("your uploads would use more than your {} MB of upload space", quota >> 20),
                )
                .action("Finish or cancel earlier imports to free upload space, then try again."));
            }
            if total > MAX_UPLOAD_BYTES {
                let _ = tokio::fs::remove_dir_all(&dir).await;
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "invalid_input",
                    format!("uploads are limited to {} MB", MAX_UPLOAD_BYTES >> 20),
                ));
            }
            tokio::io::AsyncWriteExt::write_all(&mut out, &chunk).await.map_err(ApiError::internal)?;
        }
        files.push(name);
    }
    if files.is_empty() {
        return Err(ApiError::bad_request("no files in the upload"));
    }
    if q.probe == Some(false) {
        return Ok(Json(json!({"uploadId": id, "files": files, "report": Value::Null})));
    }
    let target = if files.len() == 1 { dir.join(&files[0]) } else { dir.clone() };
    let scratch = dir.join(".scratch");
    let report = blocking(move || probe::probe(&target, &scratch)).await?;
    Ok(Json(json!({"uploadId": id, "files": files, "report": report})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBody {
    pub upload_id: String,
    #[serde(flatten)]
    pub options: ImportOptions,
}

pub async fn import_upload(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(body): Json<ImportBody>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    check_dataset_quota(&state, &user).await?;
    let dir = upload_dir(&state, &user, &body.upload_id).map_err(classify)?;
    check_key(&body.options.key, &dir).map_err(classify)?;
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let mut opts = body.options;
    let src = opts.key.rsplit_once('|').map(|(p, _)| probe::display_name(p)).unwrap_or_default();
    opts.provenance.insert("source".into(), json!(src));
    opts.provenance.insert("provider".into(), json!("upload"));
    let res = blocking(move || import::import(&st, &bl, &opts, true)).await?;
    Ok(Json(serde_json::to_value(res).map_err(ApiError::internal)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlImportBody {
    pub url: String,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(flatten)]
    pub options: ImportOptions,
}

pub async fn import_url(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(body): Json<UrlImportBody>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    check_dataset_quota(&state, &user).await?;
    let p = policy(&state);
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let out = blocking(move || -> anyhow::Result<Value> {
        net::check_url(&body.url, &p)?;
        let rc = net::verify_ranges(&body.url, &p)?;
        if !rc.supports_ranges {
            anyhow::bail!(
                "{} does not answer byte-range requests; download the file and upload it instead",
                net::short(&body.url)
            );
        }
        let vsi = format!("/vsicurl/{}", body.url);
        let report = probe::probe_remote(&vsi)?;
        let Some(key) = body.key.clone() else { return Ok(json!({"report": report, "rangeCheck": rc})) };
        if !key.starts_with(&vsi) {
            anyhow::bail!("the layer is not part of this address");
        }
        let mut opts = body.options;
        opts.key = key;
        opts.provenance.insert("url".into(), json!(body.url));
        opts.provenance.insert("rangeRequests".into(), json!("verified (206 Partial Content)"));
        if let Some(e) = &rc.etag {
            opts.provenance.insert("etag".into(), json!(e));
        }
        Ok(serde_json::to_value(import::import(&st, &bl, &opts, false)?)?)
    })
    .await?;
    Ok(Json(out))
}

pub async fn copy_public(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    check_dataset_quota(&state, &user).await?;
    let logical =
        body["logicalId"].as_str().ok_or_else(|| ApiError::bad_request("logicalId missing"))?.to_string();
    let name = body["name"].as_str().map(str::to_string);
    let ds = state.dataset.clone();
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let out = blocking(move || -> anyhow::Result<Value> {
        let Resolved::Features { gpkg, layer } = ds.resolve(&logical)? else {
            anyhow::bail!("{logical} has no features to copy")
        };
        let title = ds.dataset(&logical).and_then(|d| d["title"].as_str()).unwrap_or(&logical).to_string();
        let opts = ImportOptions {
            key: format!("{}|{layer}", gpkg.to_string_lossy()),
            name: Some(name.unwrap_or(format!("{title} (working copy)"))),
            ..Default::default()
        };
        let r = import::import(&st, &bl, &opts, true)?;
        let rec = derive::mark_public_copy(&st, &r.dataset.id, &logical, ds.id(), ds.version())?;
        Ok(json!({"dataset": rec, "issues": r.issues}))
    })
    .await?;
    Ok(Json(out))
}

// ------------------------------------------------------------------ datasets

pub async fn list(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || st.list()).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn get_one(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || st.get(&id)).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn rename(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let name = body["name"]
        .as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.len() <= 200)
        .ok_or_else(|| ApiError::bad_request("name must be 1–200 characters"))?
        .to_string();
    let st = store(&state, &user, &pid);
    let v = blocking(move || {
        let mut r = st.get(&id)?;
        r.name = name;
        st.update_record(&r)?;
        st.get(&id)
    })
    .await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn remove(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    blocking(move || st.drop_dataset(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct GeoQuery {
    pub bbox: Option<String>,
    pub filter: Option<String>,
}

pub async fn geojson(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Query(q): Query<GeoQuery>,
) -> ApiResult<Response> {
    owned(&state, &user, &pid).await?;
    let bbox = q
        .bbox
        .as_deref()
        .map(|b| b.split(',').filter_map(|v| v.parse::<f64>().ok()).collect::<Vec<_>>())
        .filter(|v| v.len() == 4)
        .map(|v| [v[0], v[1], v[2], v[3]]);
    let st = store(&state, &user, &pid);
    let v = blocking(move || {
        let rec = st.get(&id)?;
        query::geojson(&st, &rec, bbox, q.filter.as_deref())
    })
    .await?;
    let mut r = Json(v).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    Ok(r)
}

#[derive(Deserialize, Default)]
pub struct TileStyle {
    pub b: Option<String>,
    pub s: Option<String>,
    pub cm: Option<String>,
}

pub async fn tile(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id, z, x, y)): Path<(String, String, u8, u32, String)>,
    Query(style): Query<TileStyle>,
) -> ApiResult<Response> {
    owned(&state, &user, &pid).await?;
    let y: u32 = y.trim_end_matches(".png").parse().map_err(|_| ApiError::bad_request("bad tile"))?;
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let png = blocking(move || -> anyhow::Result<Option<Vec<u8>>> {
        let rec = st.get(&id)?;
        let info = rec.raster.ok_or_else(|| anyhow::anyhow!("not a raster layer"))?;
        let st = raster::RenderStyle::parse(style.b.as_deref(), style.s.as_deref(), style.cm.as_deref());
        raster::render_tile_styled(&bl.path(&info.sha256)?, &info, z, x, y, &st)
    })
    .await?;
    Ok(match png {
        Some(b) => {
            ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "private, max-age=3600")], b)
                .into_response()
        }
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

pub async fn table(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Json(req): Json<query::TableRequest>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || {
        let rec = st.get(&id)?;
        query::table(&st, &rec, &req)
    })
    .await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn select(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Json(req): Json<query::SelectRequest>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || {
        let rec = st.get(&id)?;
        query::select(&st, &rec, &req)
    })
    .await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn apply_edit(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Json(req): Json<EditRequest>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || edit::apply_edit(&st, &id, &req)).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaseBody {
    pub base_revision: i64,
}

pub async fn undo(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Json(b): Json<BaseBody>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || edit::undo(&st, &id, b.base_revision)).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn redo(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Json(b): Json<BaseBody>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || edit::redo(&st, &id, b.base_revision)).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn history(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || st.history(&id)).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn validate(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || edit::validate(&st, &id, None)).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn reproject(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let target =
        body["target"].as_str().ok_or_else(|| ApiError::bad_request("target CRS missing"))?.to_string();
    let name = body["name"].as_str().map(str::to_string);
    let st = store(&state, &user, &pid);
    let v = blocking(move || derive::reproject(&st, &id, &target, name)).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn export_file(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    owned(&state, &user, &pid).await?;
    let format: Format = serde_json::from_value(body["format"].clone())
        .map_err(|_| ApiError::bad_request("unknown export format"))?;
    let crs = body["crs"].as_str().map(str::to_string);
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let tmp =
        files_root(&state).map_err(classify)?.join("exports").join(solvor_workspace_data::model::new_id());
    let (name, bytes, mime) = blocking(move || -> anyhow::Result<(String, Vec<u8>, &'static str)> {
        let x = export::export(&st, &bl, &id, format, &tmp, crs.as_deref())?;
        let b = std::fs::read(&x.path)?;
        let _ = std::fs::remove_dir_all(&tmp);
        Ok((x.file_name, b, format.mime()))
    })
    .await?;
    let disp = format!("attachment; filename=\"{}\"", name.replace('"', ""));
    Ok((
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (header::CONTENT_DISPOSITION, disp),
            (header::CACHE_CONTROL, "no-store".into()),
        ],
        bytes,
    )
        .into_response())
}

pub async fn refresh(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let p = policy(&state);
    let v = blocking(move || services::refresh(&st, &id, &p, chrono::Utc::now())).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn refresh_due(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let p = policy(&state);
    let v = blocking(move || services::refresh_due(&st, &p, chrono::Utc::now())).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn schedule(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Json(s): Json<RefreshState>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || services::set_schedule(&st, &id, s)).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

// ------------------------------------------------------------------ services

pub async fn capabilities(
    State(state): State<Shared>,
    _user: AuthUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let p = policy(&state);
    let v = blocking(move || service_capabilities(&body, &p)).await?;
    Ok(Json(v))
}

pub fn service_capabilities(body: &Value, p: &NetPolicy) -> anyhow::Result<Value> {
    let kind = body["kind"].as_str().unwrap_or("");
    let url = body["url"].as_str().ok_or_else(|| anyhow::anyhow!("url missing"))?;
    Ok(match kind {
        "wms" => serde_json::to_value(wms::capabilities(url, p)?)?,
        "wfs" => serde_json::to_value(wfs::capabilities(url, p)?)?,
        "ogcapi" => json!({"collections": ogcapi::collections(url, p)?}),
        "rest" => serde_json::to_value(rest::preview(url, p)?)?,
        "tilejson" => tiles::tilejson(url, p)?,
        "pmtiles" => tiles::pmtiles_remote(url, p)?,
        "xyz" => tiles::xyz_raster(url, body["attribution"].as_str(), p)?,
        "vectortiles" => tiles::xyz_vector(url, body["attribution"].as_str(), p)?,
        k => anyhow::bail!("unknown service type '{k}'"),
    })
}

/// Add a service: live sources come back as a project layer source; feature services become snapshots.
pub fn add_service(st: &dyn FeatureStore, body: &Value, p: &NetPolicy) -> anyhow::Result<Value> {
    let kind = body["kind"].as_str().unwrap_or("");
    let url = body["url"].as_str().ok_or_else(|| anyhow::anyhow!("url missing"))?;
    let name = body["name"].as_str().map(str::to_string);
    let bbox: Option<[f64; 4]> = serde_json::from_value(body["bbox"].clone()).ok();
    Ok(match kind {
        "wms" => {
            let caps = wms::capabilities(url, p)?;
            let layer = body["layer"].as_str().ok_or_else(|| anyhow::anyhow!("choose a WMS layer"))?;
            let src = wms::layer_source(&caps, layer, body["style"].as_str(), url)?;
            wms::check_getmap(&src, p)?;
            json!({"source": live(src)})
        }
        "xyz" => json!({"source": live(tiles::xyz_raster(url, body["attribution"].as_str(), p)?)}),
        "vectortiles" => json!({"source": live(tiles::xyz_vector(url, body["attribution"].as_str(), p)?)}),
        "tilejson" => json!({"source": live(tiles::tilejson(url, p)?)}),
        "pmtiles" => json!({"source": live(tiles::pmtiles_remote(url, p)?)}),
        "wfs" => {
            let tn = body["typeName"].as_str().ok_or_else(|| anyhow::anyhow!("choose a feature type"))?;
            json!({"dataset": wfs::snapshot(st, url, tn, name, bbox, p)?})
        }
        "ogcapi" => {
            let c = body["collection"].as_str().ok_or_else(|| anyhow::anyhow!("choose a collection"))?;
            json!({"dataset": ogcapi::snapshot(st, url, c, name, bbox, p)?})
        }
        "rest" => {
            let mapping: rest::RestMapping =
                serde_json::from_value(body["mapping"].clone()).unwrap_or_default();
            json!({"dataset": rest::snapshot(st, url, mapping, name, p)?})
        }
        "stac" => {
            let q: stac::StacQuery = serde_json::from_value(body["query"].clone()).unwrap_or_default();
            json!({"dataset": stac::snapshot(st, url, q, name, p)?})
        }
        "ncei" | "openmeteo" => crate::eo::weather_snapshot(st, body, p)?,
        k => anyhow::bail!("unknown service type '{k}'"),
    })
}

/// Keep only the keys of the project contract's ServiceSource.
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
        if o.get("kind").and_then(Value::as_str) == Some("xyz") && o.contains_key("pmtiles") {
            o.insert("kind".into(), json!("xyz"));
        }
        o.retain(|k, val| KEYS.contains(&k.as_str()) && !val.is_null());
        if let Some(a) = o.get("attribution").and_then(Value::as_str).map(str::to_string) {
            o.insert("attribution".into(), json!(a.chars().take(500).collect::<String>()));
        }
        if let Some(t) = o.get_mut("tiles").and_then(Value::as_array_mut) {
            t.truncate(4);
        }
        if o.get("bounds").and_then(Value::as_array).is_some_and(|b| b.len() != 4) {
            o.remove("bounds");
        }
        if let Some(l) = o.get("vectorLayers") {
            let _ = l;
        }
    }
    v
}

pub async fn add(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let p = policy(&state);
    let v = blocking(move || add_service(&st, &body, &p)).await?;
    Ok(Json(v))
}

pub async fn stac_search(
    State(state): State<Shared>,
    _user: AuthUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let p = policy(&state);
    let v = blocking(move || -> anyhow::Result<Value> {
        let url = body["url"].as_str().ok_or_else(|| anyhow::anyhow!("url missing"))?;
        let q: stac::StacQuery = serde_json::from_value(body["query"].clone()).unwrap_or_default();
        let (items, pages) = stac::search(url, &q, &p)?;
        let footprints: Vec<Value> = items.iter().map(stac::footprint).collect();
        Ok(json!({"items": items, "footprints": footprints, "pages": pages}))
    })
    .await?;
    Ok(Json(v))
}

// ------------------------------------------------------------------ packages

fn token() -> String {
    const B62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut raw = [0u8; 24];
    getrandom::getrandom(&mut raw).expect("OS randomness");
    raw.iter().map(|b| B62[(*b as usize) % 62] as char).collect()
}

pub async fn estimate(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(req): Json<PackageRequest>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let ds = state.dataset.clone();
    let v = blocking(move || package::estimate(&ds, Some(&st), &req)).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn build_package(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(req): Json<PackageRequest>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let ds = state.dataset.clone();
    let ub = blobs(&state).map_err(classify)?;
    let pb = package_blobs(&state).map_err(classify)?;
    let p = policy(&state);
    let m = blocking(move || package::build_with(&ds, Some(&st), Some(&ub), &pb, &req, Some(&p))).await?;
    let t = token();
    sqlx::query(
        "INSERT INTO solvor_packages (token, owner_id, project_id, manifest) VALUES ($1, $2, $3, $4)",
    )
    .bind(&t)
    .bind(&user.id)
    .bind(&pid)
    .bind(serde_json::to_value(&m).map_err(ApiError::internal)?)
    .execute(&state.db)
    .await?;
    Ok(Json(json!({
        "token": t,
        "manifest": m,
        "manifestUrl": format!("/api/v1/packages/{t}"),
        "filesBase": format!("/api/v1/packages/{t}/files"),
        "containerUrl": format!("/api/v1/packages/{t}/container"),
    })))
}

async fn package_manifest(state: &Shared, token: &str) -> ApiResult<package::Manifest> {
    if token.len() != 24 || !token.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(ApiError::not_found());
    }
    let v: Option<Value> = sqlx::query_scalar("SELECT manifest FROM solvor_packages WHERE token = $1")
        .bind(token)
        .fetch_optional(&state.db)
        .await?;
    serde_json::from_value(v.ok_or_else(ApiError::not_found)?).map_err(ApiError::internal)
}

/// Package manifest by token (the token is the access secret; no account needed for download).
pub async fn get_package(State(state): State<Shared>, Path(token): Path<String>) -> ApiResult<Json<Value>> {
    let m = package_manifest(&state, &token).await?;
    Ok(Json(json!({"manifest": m, "filesBase": format!("/api/v1/packages/{token}/files")})))
}

pub async fn package_file(
    State(state): State<Shared>,
    Path((token, sha)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let m = package_manifest(&state, &token).await?;
    let e = m.entries.iter().find(|e| e.sha256 == sha).ok_or_else(ApiError::not_found)?.clone();
    let path = package_blobs(&state).map_err(classify)?.path(&e.sha256).map_err(classify)?;
    Ok(range_file(&path, e.bytes, &e.sha256, &headers))
}

fn range_file(path: &FsPath, len: u64, sha: &str, headers: &HeaderMap) -> Response {
    let etag = format!("\"{}\"", &sha[..20]);
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).map(|h| parse_range(h, len));
    let (status, start, end) = match range {
        Some(Some(Ok((s, e)))) => (StatusCode::PARTIAL_CONTENT, s, e),
        Some(Some(Err(()))) => {
            return (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{len}"))])
                .into_response();
        }
        _ => (StatusCode::OK, 0, len.saturating_sub(1)),
    };
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return (StatusCode::NOT_FOUND, "package file missing").into_response(),
    };
    if f.seek(SeekFrom::Start(start)).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let n = if len == 0 { 0 } else { end - start + 1 };
    let reader = stream_reader(f.take(n));
    let mut r = Response::new(Body::from_stream(reader));
    *r.status_mut() = status;
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(n));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(header::ETAG, HeaderValue::from_str(&etag).expect("ascii"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=31536000, immutable"));
    if status == StatusCode::PARTIAL_CONTENT {
        h.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{len}")).expect("ascii"),
        );
    }
    r
}

/// Stream a blocking reader in 256 KiB chunks.
/// How long a download may stall (the client reads nothing) before the server gives up on it and
/// frees the reading thread and anything the reader owns, such as a staged export file.
const STALLED_DOWNLOAD: std::time::Duration = std::time::Duration::from_secs(120);

pub(crate) fn stream_reader<R: Read + Send + 'static>(
    mut r: R,
) -> impl futures_core::Stream<Item = std::io::Result<Vec<u8>>> + Send {
    let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(4);
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let send = |item| runtime.block_on(tokio::time::timeout(STALLED_DOWNLOAD, tx.send(item)));
        let mut buf = vec![0u8; 256 << 10];
        loop {
            match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    // Closed by the client, or stalled: stop reading and drop the reader.
                    if !matches!(send(Ok(buf[..n].to_vec())), Ok(Ok(()))) {
                        break;
                    }
                }
                Err(e) => {
                    let _ = send(Err(e));
                    break;
                }
            }
        }
    });
    ReceiverStream { rx }
}

struct ReceiverStream<T> {
    rx: tokio::sync::mpsc::Receiver<T>,
}

impl<T> futures_core::Stream for ReceiverStream<T> {
    type Item = T;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<T>> {
        self.rx.poll_recv(cx)
    }
}

pub async fn package_container(
    State(state): State<Shared>,
    Path(token): Path<String>,
) -> ApiResult<Response> {
    let m = package_manifest(&state, &token).await?;
    let pb = package_blobs(&state).map_err(classify)?;
    let out = files_root(&state).map_err(classify)?.join("exports").join(format!(
        "{}.{}",
        m.id,
        solvor_workspace_data::package::PACKAGE_EXT
    ));
    let o2 = out.clone();
    let m2 = m.clone();
    let len = blocking(move || {
        std::fs::create_dir_all(o2.parent().expect("dir"))?;
        if !o2.exists() {
            package::write_container(&m2, &pb, &o2)?;
        }
        Ok(std::fs::metadata(&o2)?.len())
    })
    .await?;
    let f = std::fs::File::open(&out).map_err(ApiError::internal)?;
    let mut r = Response::new(Body::from_stream(stream_reader(f)));
    let fname: String =
        m.name.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!(
            "attachment; filename=\"{fname}.{}\"",
            solvor_workspace_data::package::PACKAGE_EXT
        ))
        .map_err(ApiError::internal)?,
    );
    Ok(r)
}

pub async fn list_packages(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let rows: Vec<(String, Value, chrono::DateTime<chrono::Utc>)> =
        sqlx::query_as("SELECT token, manifest, created_at FROM solvor_packages WHERE owner_id = $1 AND project_id = $2 ORDER BY created_at DESC")
            .bind(&user.id)
            .bind(&pid)
            .fetch_all(&state.db)
            .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(t, m, at)| json!({"token": t, "name": m["name"], "totalBytes": m["totalBytes"], "coverage": m["coverage"], "createdAt": at.to_rfc3339(),
            "manifestUrl": format!("/api/v1/packages/{t}"), "containerUrl": format!("/api/v1/packages/{t}/container")}))
        .collect::<Vec<_>>())))
}

pub async fn delete_package(
    State(state): State<Shared>,
    user: AuthUser,
    Path(token): Path<String>,
) -> ApiResult<StatusCode> {
    let r = sqlx::query("DELETE FROM solvor_packages WHERE token = $1 AND owner_id = $2")
        .bind(&token)
        .bind(&user.id)
        .execute(&state.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}
