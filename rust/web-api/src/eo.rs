//! Hosted adapter for Phase 4: imagery search and assets, pixel values, dataset time, weather
//! sources and georeferencing fits. Every handler runs the shared `solvor-workspace-data` code
//! against the owner- and project-scoped store, like the desktop commands.

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use solvor_workspace_data::{
    analysis::raster::georef, eo, model::TimeInfo, store::FeatureStore, time, weather,
};

use crate::{
    Shared,
    auth::AuthUser,
    error::{ApiError, ApiResult},
    userdata::{blobs, blocking, classify, owned, policy, safe_file_name, store, upload_dir},
};

#[derive(Deserialize)]
pub struct Point {
    pub lon: f64,
    pub lat: f64,
}

pub async fn value(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Query(p): Query<Point>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let v = blocking(move || eo::sample(&st.get(&id)?, &bl, p.lon, p.lat)).await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct TimeBody {
    pub time: Option<TimeInfo>,
}

pub async fn set_time(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Json(b): Json<TimeBody>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let rec = blocking(move || eo::set_time(&st, &id, b.time)).await?;
    Ok(Json(serde_json::to_value(rec).map_err(ApiError::internal)?))
}

#[derive(Deserialize)]
pub struct PreviewQuery {
    pub max: Option<usize>,
}

pub async fn pixels(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, id)): Path<(String, String)>,
    Query(q): Query<PreviewQuery>,
) -> ApiResult<Response> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let (png, scale, size) =
        blocking(move || eo::pixel_preview(&st.get(&id)?, &bl, q.max.unwrap_or(1024).min(4096))).await?;
    let mut r = ([(header::CONTENT_TYPE, "image/png")], png).into_response();
    let h = r.headers_mut();
    h.insert("x-solvor-scale", HeaderValue::from_str(&scale.to_string()).map_err(ApiError::internal)?);
    h.insert(
        "x-solvor-size",
        HeaderValue::from_str(&format!("{},{}", size[0], size[1])).map_err(ApiError::internal)?,
    );
    Ok(r)
}

pub async fn materialize(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(b): Json<eo::MaterializeRequest>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let bl = blobs(&state).map_err(classify)?;
    let p = policy(&state);
    let rec = blocking(move || eo::materialize(&st, &bl, &b, &p)).await?;
    Ok(Json(json!({"dataset": rec})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineBody {
    pub dataset_id: String,
    #[serde(default)]
    pub bbox: Option<[f64; 4]>,
    #[serde(default)]
    pub datetime: Option<String>,
    #[serde(default)]
    pub max_cloud: Option<f64>,
}

pub async fn offline(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(b): Json<OfflineBody>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let st = store(&state, &user, &pid);
    let v =
        blocking(move || eo::offline_search(&st, &b.dataset_id, b.bbox, b.datetime.as_deref(), b.max_cloud))
            .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhcnBody {
    pub upload_id: String,
    pub file: String,
    #[serde(default)]
    pub station: weather::Station,
    #[serde(default)]
    pub name: Option<String>,
}

pub async fn ghcn(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(b): Json<GhcnBody>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let dir = upload_dir(&state, &user, &b.upload_id).map_err(classify)?;
    let name = safe_file_name(&b.file).ok_or_else(|| ApiError::bad_request("invalid file name"))?;
    let st = store(&state, &user, &pid);
    let v = blocking(move || -> anyhow::Result<Value> {
        let bytes = std::fs::read(dir.join(&name))?;
        let (rec, summary) = weather::import_ghcn(&st, &bytes, &b.station, b.name, &name)?;
        Ok(json!({"dataset": rec, "summary": summary}))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FitBody {
    pub gcps: Vec<georef::Gcp>,
    #[serde(default)]
    pub order: Option<u8>,
    pub gcp_crs: String,
}

pub async fn georef_fit(_user: AuthUser, Json(b): Json<FitBody>) -> ApiResult<Json<Value>> {
    match georef::fit(&b.gcps, b.order, &b.gcp_crs) {
        Ok(f) => Ok(Json(serde_json::to_value(f).map_err(ApiError::internal)?)),
        Err(e) => {
            let mut err = ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_input", e.message.clone());
            if let Some(a) = e.action {
                err = err.action(a);
            }
            Err(err.with_detail(json!({"code": e.code})))
        }
    }
}

#[derive(Deserialize)]
pub struct FramesQuery {
    pub start: String,
    pub end: String,
    pub step: time::Step,
}

pub async fn frames(Query(q): Query<FramesQuery>) -> ApiResult<Json<Value>> {
    let f =
        time::frames(&q.start, &q.end, q.step, 5000).map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    Ok(Json(json!({"frames": f})))
}

/// Weather snapshots (`ncei` observations, `openmeteo` forecast or reanalysis).
pub fn weather_snapshot(
    st: &dyn FeatureStore,
    body: &Value,
    p: &solvor_workspace_data::net::NetPolicy,
) -> anyhow::Result<Value> {
    let kind = body["kind"].as_str().unwrap_or("");
    let url = body["url"].as_str().ok_or_else(|| anyhow::anyhow!("url missing"))?;
    let q: weather::WeatherQuery = serde_json::from_value(body["query"].clone()).unwrap_or_default();
    let rec = weather::snapshot(st, kind, url, q, body["name"].as_str().map(str::to_string), p)?;
    Ok(json!({"dataset": rec}))
}
