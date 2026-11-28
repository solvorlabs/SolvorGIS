//! Cartography routes: field summaries and chart aggregates for the style editor and dashboards,
//! and print-layout preview and export. The scene, its labels and every export format come from
//! `solvor_workspace_data::cartography`, which the desktop calls with the same inputs.

use axum::{
    Json,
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
    userdata::{blobs, blocking, classify, files_root, owned, store},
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
async fn document(state: &Shared, user: &AuthUser, pid: &str, body: &Value) -> ApiResult<(Value, i64)> {
    let (doc, revision) = if body["document"].is_object() {
        (body["document"].clone(), body["revision"].as_i64().unwrap_or(0))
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
fn basemap_of(body: &Value) -> ApiResult<Option<cartography::BasemapImage>> {
    match body.get("basemap") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| ApiError::bad_request(format!("invalid basemap image: {e}"))),
    }
}

pub async fn preview(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, lid)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let (doc, revision) = document(&state, &user, &pid, &body).await?;
    let dpi = body["dpi"].as_f64().unwrap_or(48.0);
    let basemap = basemap_of(&body)?;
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

pub async fn export(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, lid)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    owned(&state, &user, &pid).await?;
    let parsed: ExportBody = serde_json::from_value(body.clone())
        .map_err(|e| ApiError::bad_request(format!("invalid export request: {e}")))?;
    let (doc, revision) = document(&state, &user, &pid, &body).await?;
    let basemap = basemap_of(&body)?;
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let ds = state.dataset.clone();
    let root =
        files_root(&state).map_err(classify)?.join("print").join(solvor_workspace_data::model::new_id());
    let (x, bytes) = blocking(move || {
        let work = root.join("work");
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
        let r = cartography::layout_export(&job, &parsed.request, &root)
            .and_then(|x| Ok((std::fs::read(&x.path)?, x)));
        let _ = std::fs::remove_dir_all(&root);
        let (b, x) = r?;
        Ok((x, b))
    })
    .await?;
    let disp = format!("attachment; filename=\"{}\"", x.file_name.replace('"', ""));
    // Header values must be visible ASCII: keep this to the digest and raster size.
    let report = serde_json::json!({"digest": x.scene_digest, "width": x.width, "height": x.height, "dpi": x.dpi, "labelsPlaced": x.report.labels_placed, "labelsSkipped": x.report.labels_skipped}).to_string();
    Ok((
        [
            (header::CONTENT_TYPE, x.mime.to_string()),
            (header::CONTENT_DISPOSITION, disp),
            (header::CACHE_CONTROL, "no-store".into()),
            (header::HeaderName::from_static("x-solvor-export"), report),
        ],
        bytes,
    )
        .into_response())
}
