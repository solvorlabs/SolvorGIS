//! Hosted adapter for the shared engine operations (same code as the desktop adapter).

use axum::{
    Json,
    extract::State,
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use solvor_gis_engine::{
    dataset::Resolved,
    elevation,
    query::{self, FeatureQuery},
};

use crate::{
    Shared,
    auth::AuthUser,
    error::{ApiError, ApiResult},
};

pub async fn catalog(State(state): State<Shared>) -> Response {
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/json")),
            (header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=300")),
        ],
        state.catalog_json.clone(),
    )
        .into_response()
}

pub async fn query(
    State(state): State<Shared>,
    _user: AuthUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let errors = solvor_contracts::validate("feature-query.schema.json", &body);
    if !errors.is_empty() {
        return Err(ApiError::bad_request(errors.join("; ")));
    }
    let q: FeatureQuery = serde_json::from_value(body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let ds = state.dataset.clone();
    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        match ds.resolve(&q.dataset_logical_id)? {
            Resolved::Features { gpkg, layer } => query::query(&gpkg, &layer, &q),
            _ => anyhow::bail!("dataset {} has no feature store", q.dataset_logical_id),
        }
    })
    .await
    .map_err(ApiError::internal)??;
    Ok(Json(serde_json::to_value(res).map_err(ApiError::internal)?))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeaturesBody {
    pub dataset_logical_id: String,
    pub ids: Vec<i64>,
}

pub async fn features(
    State(state): State<Shared>,
    _user: AuthUser,
    Json(b): Json<FeaturesBody>,
) -> ApiResult<Json<Value>> {
    let ds = state.dataset.clone();
    let recs = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        match ds.resolve(&b.dataset_logical_id)? {
            Resolved::Features { gpkg, layer } => query::features(&gpkg, &layer, &b.ids),
            _ => anyhow::bail!("dataset {} has no feature store", b.dataset_logical_id),
        }
    })
    .await
    .map_err(ApiError::internal)??;
    Ok(Json(json!({"features": recs})))
}

#[derive(Debug, Deserialize)]
pub struct ElevationBody {
    pub points: Vec<[f64; 2]>,
}

pub async fn elevation(
    State(state): State<Shared>,
    _user: AuthUser,
    Json(b): Json<ElevationBody>,
) -> ApiResult<Json<Value>> {
    let ds = state.dataset.clone();
    let samples = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let dem = ds.elevation_raster().ok_or_else(|| anyhow::anyhow!("no elevation dataset"))?;
        elevation::sample(&dem, &b.points)
    })
    .await
    .map_err(ApiError::internal)??;
    Ok(Json(json!({"samples": samples})))
}
