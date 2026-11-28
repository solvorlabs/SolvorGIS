//! Location routes: place search, reverse lookup, coordinate parsing, routes and stop
//! optimization. The hosted data set and the desktop use the same `LocationService`, so the same
//! search index and routing graph give the same answers.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use serde_json::Value;
use solvor_workspace_data::location::{
    LocationError, LocationService, coords,
    routing::{Mode, Objective, OptimizeRequest, RouteRequest},
    search::{ReverseQuery, SearchQuery},
};

use crate::{
    Shared,
    auth::AuthUser,
    error::{ApiError, ApiResult},
    userdata::owned,
};

pub fn service(state: &Shared) -> Arc<LocationService> {
    let ds = state.dataset.clone();
    let key = format!("{}|{}", ds.root.display(), ds.version());
    state.location.get(&key, || LocationService::from_catalog(&ds.catalog, &|rel| ds.file(rel).map(|f| f.0)))
}

fn api(e: LocationError) -> ApiError {
    let (status, code) = match e.code {
        "invalid_input" | "invalid_crs" | "missing_crs_grid" => (StatusCode::BAD_REQUEST, e.code),
        "no_road_nearby" => (StatusCode::BAD_REQUEST, "invalid_input"),
        "offline_coverage" | "missing_resource" => (StatusCode::CONFLICT, "offline_coverage"),
        "internal" => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        _ => (StatusCode::BAD_REQUEST, "invalid_input"),
    };
    let mut a = ApiError::new(status, code, e.message);
    a.action = e.action;
    a
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, LocationError> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(ApiError::internal)?.map_err(api)
}

fn val<T: serde::Serialize>(v: T) -> Result<Value, LocationError> {
    serde_json::to_value(v).map_err(LocationError::internal)
}

pub async fn info(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let s = state.clone();
    Ok(Json(blocking(move || Ok(service(&s).info())).await?))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchParams {
    pub q: String,
    /// "lon,lat"
    #[serde(default)]
    pub near: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    /// comma-separated kinds
    #[serde(default)]
    pub kinds: Option<String>,
    #[serde(default)]
    pub radius_m: Option<f64>,
}

fn pair(s: &str) -> Option<[f64; 2]> {
    let v: Vec<f64> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    (v.len() == 2).then(|| [v[0], v[1]])
}

pub async fn search(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Query(p): Query<SearchParams>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let q = SearchQuery {
        q: p.q,
        near: p.near.as_deref().and_then(pair),
        limit: p.limit,
        kinds: p
            .kinds
            .map(|k| k.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()),
        radius_m: p.radius_m,
    };
    let s = state.clone();
    Ok(Json(blocking(move || val(service(&s).search(&q)?)).await?))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReverseParams {
    pub lon: f64,
    pub lat: f64,
    #[serde(default)]
    pub kinds: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub radius_m: Option<f64>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub units: Option<String>,
    #[serde(default)]
    pub by: Option<String>,
    #[serde(default)]
    pub mode: Option<Mode>,
    #[serde(default)]
    pub objective: Option<Objective>,
}

pub async fn reverse(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Query(p): Query<ReverseParams>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let q = ReverseQuery {
        lon: p.lon,
        lat: p.lat,
        kinds: p
            .kinds
            .map(|k| k.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()),
        category: p.category,
        radius_m: p.radius_m,
        limit: p.limit,
        units: p.units,
    };
    let by = (p.by.as_deref() == Some("route"))
        .then(|| (p.mode.unwrap_or_default(), p.objective.unwrap_or_default()));
    let s = state.clone();
    Ok(Json(blocking(move || val(service(&s).reverse(&q, by)?)).await?))
}

pub async fn coordinates(_user: AuthUser, Json(b): Json<coords::CoordRequest>) -> ApiResult<Json<Value>> {
    Ok(Json(blocking(move || val(coords::parse(&b)?)).await?))
}

pub async fn route(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(b): Json<RouteRequest>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let s = state.clone();
    Ok(Json(blocking(move || val(service(&s).router()?.route(&b)?)).await?))
}

pub async fn optimize(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(b): Json<OptimizeRequest>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let s = state.clone();
    Ok(Json(blocking(move || val(service(&s).router()?.optimize(&b)?)).await?))
}
