//! Cartography routes: field summaries and chart aggregates for the style editor and dashboards,
//! and print-layout preview and export. The scene, its labels and every export format come from
//! `solvor_workspace_data::cartography`, which the desktop calls with the same inputs.

use std::{fs::File, io};

use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::Value;
use solvor_project_store::migrate::migrate_document;
use solvor_workspace_data::cartography::{self, ChartRequest, ExportRequest, LayoutJob, SummaryRequest};

use crate::{
    Shared,
    auth::AuthUser,
    error::{ApiError, ApiResult},
    userdata::{blobs, blocking, classify, files_root, owned, store, stream_reader},
};

pub async fn summary(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(req): Json<SummaryRequest>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let ds = state.dataset.clone();
    let v =
        blocking(move || Ok(serde_json::to_value(cartography::summary_for(&st, Some(&ds), &req)?)?)).await?;
    Ok(Json(v))
}

pub async fn aggregate(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(req): Json<ChartRequest>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let ds = state.dataset.clone();
    let v = blocking(move || Ok(serde_json::to_value(cartography::aggregate_for(&st, Some(&ds), &req)?)?))
        .await?;
    Ok(Json(v))
}

/// The document to render: the one in the request (unsaved edits in the layout editor) or the
/// saved one. Either way it is migrated and must belong to this project.
async fn document(
    state: &Shared,
    user: &AuthUser,
    pid: &str,
    supplied: Option<Value>,
    revision: i64,
) -> ApiResult<(Value, i64)> {
    let (doc, revision) = if let Some(doc) = supplied.filter(Value::is_object) {
        (doc, revision)
    } else {
        let row: Option<(i64, Value)> =
            sqlx::query_as("SELECT revision, document FROM projects WHERE id = $1 AND owner_id = $2")
                .bind(pid)
                .bind(&user.id)
                .fetch_optional(&state.db)
                .await?;
        let (r, d) = row.ok_or_else(ApiError::not_found)?;
        (d, r)
    };
    let (doc, _) = migrate_document(doc).map_err(|e| ApiError::bad_request(e.to_string()))?;
    if doc["id"].as_str() != Some(pid) {
        return Err(ApiError::bad_request("document id does not match project id"));
    }
    Ok((doc, revision))
}

/// The on-screen basemap image sent with a preview or export request, if any.
fn basemap_of(image: Value) -> ApiResult<Option<cartography::BasemapImage>> {
    serde_json::from_value(image).map_err(|e| ApiError::bad_request(format!("invalid basemap image: {e}")))
}

pub async fn preview(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, lid)): Path<(String, String)>,
    Json(mut body): Json<Value>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let submitted = body.get_mut("document").map(Value::take);
    let revision = body["revision"].as_i64().unwrap_or(0);
    let (doc, revision) = document(&state, &user, &pid, submitted, revision).await?;
    let dpi = body["dpi"].as_f64().unwrap_or(48.0);
    let basemap = basemap_of(body.get_mut("basemap").map(Value::take).unwrap_or_default())?;
    drop(body);
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let ds = state.dataset.clone();
    let work =
        files_root(&state).map_err(classify)?.join("print").join(solvor_workspace_data::model::new_id());
    let v = blocking(move || {
        std::fs::create_dir_all(&work)?;
        let job = LayoutJob {
            basemap: basemap.as_ref(),
            doc: &doc,
            revision,
            layout_id: &lid,
            dataset: Some(&ds),
            store: &st,
            blobs: &bl,
            work: &work,
        };
        let r = cartography::layout_preview(&job, dpi);
        let _ = std::fs::remove_dir_all(&work);
        r
    })
    .await?;
    Ok(Json(v))
}

#[derive(Debug, Deserialize)]
pub struct ExportBody {
    #[serde(flatten)]
    pub request: ExportRequest,
    #[serde(default)]
    pub document: Option<Value>,
    #[serde(default)]
    pub revision: Option<i64>,
}

// The reader owns the temporary directory until the download finishes or the client closes it.
// The file field drops before the directory so cleanup also succeeds on Windows.
struct StagedExport {
    file: File,
    _dir: tempfile::TempDir,
}

impl io::Read for StagedExport {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.file.read(bytes)
    }
}

/// Removes staged exports left behind by a server that stopped mid-download. A live download
/// finishes or is dropped as stalled well within this age.
fn sweep_stale_exports(root: &std::path::Path) {
    const STALE: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if old.is_some_and(|age| age > STALE) && entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub async fn export(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, lid)): Path<(String, String)>,
    Json(mut body): Json<Value>,
) -> ApiResult<Response> {
    owned(&state, &user, &pid).await?;
    let image = body.get_mut("basemap").map(Value::take).unwrap_or_default();
    let parsed: ExportBody = serde_json::from_value(body)
        .map_err(|e| ApiError::bad_request(format!("invalid export request: {e}")))?;
    let (doc, revision) =
        document(&state, &user, &pid, parsed.document, parsed.revision.unwrap_or(0)).await?;
    let basemap = basemap_of(image)?;
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let ds = state.dataset.clone();
    let root = files_root(&state).map_err(classify)?.join("print");
    let (x, file) = blocking(move || {
        std::fs::create_dir_all(&root)?;
        sweep_stale_exports(&root);
        let dir = tempfile::tempdir_in(root)?;
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work)?;
        let job = LayoutJob {
            basemap: basemap.as_ref(),
            doc: &doc,
            revision,
            layout_id: &lid,
            dataset: Some(&ds),
            store: &st,
            blobs: &bl,
            work: &work,
        };
        let x = cartography::layout_export(&job, &parsed.request, dir.path())?;
        let file = File::open(&x.path)?;
        let _ = std::fs::remove_dir_all(work);
        Ok((x, StagedExport { file, _dir: dir }))
    })
    .await?;
    let disp = format!("attachment; filename=\"{}\"", x.file_name.replace('"', ""));
    // Header values must be visible ASCII: keep this to the digest and raster size.
    let report = serde_json::json!({"digest": x.scene_digest, "width": x.width, "height": x.height, "dpi": x.dpi, "labelsPlaced": x.report.labels_placed, "labelsSkipped": x.report.labels_skipped}).to_string();
    Ok((
        [
            (header::CONTENT_TYPE, x.mime.to_string()),
            (header::CONTENT_LENGTH, x.bytes.to_string()),
            (header::CONTENT_DISPOSITION, disp),
            (header::CACHE_CONTROL, "no-store".into()),
            (header::HeaderName::from_static("x-solvor-export"), report),
        ],
        Body::from_stream(stream_reader(file)),
    )
        .into_response())
}
