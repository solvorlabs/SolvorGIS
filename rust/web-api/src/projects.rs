//! Account-scoped project persistence. Every query filters by owner; another account's
//! project is indistinguishable from a missing one (404).

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use solvor_project_store::migrate::migrate_document;

use crate::{
    Shared,
    auth::{AuthUser, ulid_like},
    error::{ApiError, ApiResult},
};

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    /// Only projects whose map extent intersects this bbox (w,s,e,n), via the GiST index.
    pub bbox: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    pub document: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveBody {
    pub base_revision: i64,
    pub document: Value,
}

fn validate(doc: &Value) -> ApiResult<()> {
    let errors = solvor_contracts::validate("project.schema.json", doc);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!("invalid project: {}", errors.join("; "))))
    }
}

/// Approximate the main view's visible extent (for spatial metadata and discovery).
fn view_extent(doc: &Value) -> Option<[f64; 4]> {
    let v = doc["views"].as_array()?.first()?;
    let (lon, lat, z) = (v["center"][0].as_f64()?, v["center"][1].as_f64()?, v["zoom"].as_f64()?);
    let half_lon = 360.0 / 2f64.powf(z) * 1.5;
    let half_lat = half_lon * lat.to_radians().cos().max(0.05);
    Some([
        (lon - half_lon).max(-180.0),
        (lat - half_lat).max(-85.0),
        (lon + half_lon).min(180.0),
        (lat + half_lat).min(85.0),
    ])
}

fn summary(row: &(String, String, i64, chrono::DateTime<chrono::Utc>)) -> Value {
    json!({"id": row.0, "name": row.1, "revision": row.2, "updatedAt": row.3.to_rfc3339()})
}

pub async fn list(
    State(state): State<Shared>,
    user: AuthUser,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let rows: Vec<(String, String, i64, chrono::DateTime<chrono::Utc>)> = match q.bbox {
        Some(b) => {
            let v: Vec<f64> = b.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if v.len() != 4 {
                return Err(ApiError::bad_request("bbox must be w,s,e,n"));
            }
            sqlx::query_as(
                "SELECT id, name, revision, updated_at FROM projects
                 WHERE owner_id = $1 AND extent && ST_MakeEnvelope($2, $3, $4, $5, 4326)
                 ORDER BY updated_at DESC",
            )
            .bind(&user.id).bind(v[0]).bind(v[1]).bind(v[2]).bind(v[3])
            .fetch_all(&state.db)
            .await?
        }
        None => {
            sqlx::query_as("SELECT id, name, revision, updated_at FROM projects WHERE owner_id = $1 ORDER BY updated_at DESC")
                .bind(&user.id)
                .fetch_all(&state.db)
                .await?
        }
    };
    Ok(Json(Value::Array(rows.iter().map(summary).collect())))
}

pub async fn create(
    State(state): State<Shared>,
    user: AuthUser,
    Json(body): Json<CreateBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let mut doc = body.document;
    let id = format!("project_{}", ulid_like());
    doc["id"] = json!(id);
    let (doc, _) = migrate_document(doc).map_err(|e| ApiError::bad_request(e.to_string()))?;
    validate(&doc)?;
    let e = view_extent(&doc);
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "INSERT INTO projects (id, owner_id, name, schema_version, revision, document, extent)
         VALUES ($1, $2, $3, $4, 1, $5, CASE WHEN $6::float8 IS NULL THEN NULL ELSE ST_MakeEnvelope($6, $7, $8, $9, 4326) END)",
    )
    .bind(&id).bind(&user.id).bind(doc["name"].as_str().unwrap_or("Untitled")).bind(doc["schemaVersion"].as_i64().unwrap_or(2) as i32)
    .bind(&doc).bind(e.map(|b| b[0])).bind(e.map(|b| b[1])).bind(e.map(|b| b[2])).bind(e.map(|b| b[3]))
    .execute(&mut *tx).await?;
    sqlx::query("INSERT INTO project_revisions (project_id, revision, document) VALUES ($1, 1, $2)")
        .bind(&id)
        .bind(&doc)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!({"id": id, "revision": 1, "document": doc}))))
}

pub async fn get(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let row: Option<(i64, Value)> =
        sqlx::query_as("SELECT revision, document FROM projects WHERE id = $1 AND owner_id = $2")
            .bind(&id)
            .bind(&user.id)
            .fetch_optional(&state.db)
            .await?;
    let (revision, doc) = row.ok_or_else(ApiError::not_found)?;
    // Saved by a newer app: return it as stored, read-only (saves over it are refused).
    let schema = doc["schemaVersion"].as_i64().unwrap_or(0);
    if schema > solvor_contracts::PROJECT_SCHEMA_VERSION {
        return Ok(Json(
            json!({"id": id, "revision": revision, "document": doc, "migratedFrom": [], "newerSchema": schema}),
        ));
    }
    // Roll older documents forward on read (the stored copy stays recoverable in project_revisions).
    let (doc, migrated) = migrate_document(doc).map_err(ApiError::internal)?;
    Ok(Json(json!({"id": id, "revision": revision, "document": doc, "migratedFrom": migrated})))
}

/// The data a signed-in browser needs to open a project directly.
pub async fn bootstrap(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let email = user.email.clone();
    let Json(project) = get(State(state.clone()), user.clone(), Path(id.clone())).await?;
    let (datasets, jobs) = tokio::join!(
        crate::userdata::list(State(state.clone()), user.clone(), Path(id.clone())),
        crate::jobs::list(
            State(state.clone()),
            user,
            Path(id),
            Query(crate::jobs::ListQuery { limit: Some(60) })
        ),
    );
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(json!({
            "account": {"email": email},
            "catalog": &state.dataset.catalog,
            "project": project,
            "datasets": datasets.ok().map(|Json(list)| list),
            "jobs": jobs.ok().map(|Json(mut reply)| reply["jobs"].take()),
        })),
    )
        .into_response())
}

pub async fn save(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<SaveBody>,
) -> ApiResult<Json<Value>> {
    if body.document["id"].as_str() != Some(id.as_str()) {
        return Err(ApiError::bad_request("document id does not match project id"));
    }
    validate(&body.document)?;
    let e = view_extent(&body.document);
    let mut tx = state.db.begin().await?;
    let head: Option<(i64, i32)> =
        sqlx::query_as("SELECT revision, COALESCE((document->>'schemaVersion')::int, 0) FROM projects WHERE id = $1 AND owner_id = $2 FOR UPDATE")
            .bind(&id)
            .bind(&user.id)
            .fetch_optional(&mut *tx)
            .await?;
    let (head, head_schema) = head.ok_or_else(ApiError::not_found)?;
    if i64::from(head_schema) > solvor_contracts::PROJECT_SCHEMA_VERSION {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "newer_version",
            format!(
                "this project was saved by a newer version of Solvor GIS (project format {head_schema}); it is read-only here"
            ),
        )
        .action("Open it with the newer version to edit it."));
    }
    if head != body.base_revision {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "invalid_input",
            format!("stale revision: base {}, current {head}", body.base_revision),
        )
        .action("Reload the project to get the latest changes."));
    }
    let next = head + 1;
    sqlx::query(
        "UPDATE projects SET revision = $3, document = $4, name = $5, updated_at = now(),
                extent = CASE WHEN $6::float8 IS NULL THEN NULL ELSE ST_MakeEnvelope($6, $7, $8, $9, 4326) END
         WHERE id = $1 AND owner_id = $2",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(next)
    .bind(&body.document)
    .bind(body.document["name"].as_str().unwrap_or("Untitled"))
    .bind(e.map(|b| b[0]))
    .bind(e.map(|b| b[1]))
    .bind(e.map(|b| b[2]))
    .bind(e.map(|b| b[3]))
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO project_revisions (project_id, revision, document) VALUES ($1, $2, $3)")
        .bind(&id)
        .bind(next)
        .bind(&body.document)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM project_revisions WHERE project_id = $1 AND revision <= $2")
        .bind(&id)
        .bind(next - 100)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"id": id, "revision": next})))
}

pub async fn remove(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let r = sqlx::query("DELETE FROM projects WHERE id = $1 AND owner_id = $2")
        .bind(&id)
        .bind(&user.id)
        .execute(&state.db)
        .await?;
    if r.rows_affected() == 0 { Err(ApiError::not_found()) } else { Ok(StatusCode::NO_CONTENT) }
}
