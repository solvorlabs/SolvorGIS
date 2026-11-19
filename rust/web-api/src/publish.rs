//! Public map publishing around committed project revisions.
//!
//! * Publishing needs explicit consent and the *current committed* revision (no drafts).
//! * The public payload is a sanitized snapshot: no owner, project id or private sources.
//!   Layers whose datasets are not in the public catalog are excluded and reported.
//! * Public responses are cacheable for a bounded time (60 s) so unpublishing propagates;
//!   revoked tokens answer 410 Gone with `no-store`.

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Shared,
    auth::AuthUser,
    error::{ApiError, ApiResult},
};

pub const PUBLIC_MAX_AGE_S: u32 = 60;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishBody {
    pub revision: i64,
    #[serde(default)]
    pub consent: bool,
    pub title: Option<String>,
}

fn new_token() -> String {
    const B62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut raw = [0u8; 22];
    getrandom::getrandom(&mut raw).expect("OS randomness");
    raw.iter().map(|b| B62[(*b as usize) % 62] as char).collect()
}

/// Keep only layers backed by public catalog datasets; return (tree, excluded layer names).
fn sanitize_tree(
    nodes: &[Value],
    is_public: &dyn Fn(&str) -> bool,
    excluded: &mut Vec<String>,
) -> Vec<Value> {
    let mut out = Vec::new();
    for n in nodes {
        match n["kind"].as_str() {
            Some("group") => {
                let mut g = n.clone();
                g["children"] = Value::Array(sanitize_tree(
                    n["children"].as_array().map(Vec::as_slice).unwrap_or(&[]),
                    is_public,
                    excluded,
                ));
                out.push(g);
            }
            _ => {
                let ds = n["source"]["datasetLogicalId"].as_str().unwrap_or_default();
                if is_public(ds) {
                    out.push(n.clone());
                } else {
                    excluded.push(n["name"].as_str().unwrap_or("layer").to_string());
                }
            }
        }
    }
    out
}

pub async fn create(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<PublishBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if !body.consent {
        return Err(ApiError::bad_request(
            "publishing requires consent to make this map and its data public",
        )
        .action("Confirm that the map may be shared publicly."));
    }
    let row: Option<(i64, Value)> =
        sqlx::query_as("SELECT revision, document FROM projects WHERE id = $1 AND owner_id = $2")
            .bind(&id)
            .bind(&user.id)
            .fetch_optional(&state.db)
            .await?;
    let (head, doc) = row.ok_or_else(ApiError::not_found)?;
    if body.revision != head {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "invalid_input",
            format!("revision {} is not the committed revision {head}", body.revision),
        )
        .action("Wait for the project to finish saving, then publish again."));
    }
    let ds = state.dataset.clone();
    let mut excluded = Vec::new();
    let tree = sanitize_tree(
        doc["layerTree"].as_array().map(Vec::as_slice).unwrap_or(&[]),
        &|d| ds.is_public_dataset(d),
        &mut excluded,
    );
    let mut public_doc = doc.clone();
    public_doc["layerTree"] = Value::Array(tree);
    // The public document carries a neutral id: the real project id stays private.
    public_doc["id"] = json!(format!("project_{}", "0".repeat(26)));
    public_doc.as_object_mut().map(|o| o.remove("firstUseTask"));
    let attribution: Vec<String> = {
        let mut a: Vec<String> = ds.catalog["sources"]
            .as_object()
            .map(|s| s.values().filter_map(|v| v["attribution"].as_str().map(String::from)).collect())
            .unwrap_or_default();
        a.sort();
        a.dedup();
        a
    };
    let token = new_token();
    let title = body
        .title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| doc["name"].as_str().unwrap_or("Map").to_string());
    let data_set = json!({"id": ds.id(), "version": ds.version()});
    let public_map = json!({
        "token": token, "viewerVersion": solvor_contracts::VIEWER_VERSION, "title": title,
        "publishedAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "revision": head, "document": public_doc, "dataSet": data_set, "attribution": attribution,
        "excludedLayers": excluded,
    });
    let errors = solvor_contracts::validate("publication.schema.json", &public_map);
    if !errors.is_empty() {
        return Err(ApiError::internal(errors.join("; ")));
    }
    sqlx::query(
        "INSERT INTO publications (token, project_id, owner_id, revision, title, public_map, viewer_version, consent_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, now())",
    )
    .bind(&token).bind(&id).bind(&user.id).bind(head).bind(&title).bind(&public_map).bind(solvor_contracts::VIEWER_VERSION as i32)
    .execute(&state.db).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"token": token, "path": format!("/m/{token}"),
        "url": format!("{}/m/{token}", state.config.api.public_base_url.trim_end_matches('/')),
        "revision": head, "excludedLayers": public_map["excludedLayers"]})),
    ))
}

pub async fn list(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let owns: Option<(String,)> = sqlx::query_as("SELECT id FROM projects WHERE id = $1 AND owner_id = $2")
        .bind(&id)
        .bind(&user.id)
        .fetch_optional(&state.db)
        .await?;
    owns.ok_or_else(ApiError::not_found)?;
    let rows: Vec<PublicationRow> = sqlx::query_as(
        "SELECT token, revision, title, created_at, revoked_at FROM publications WHERE project_id = $1 AND owner_id = $2 ORDER BY created_at DESC",
    )
    .bind(&id).bind(&user.id).fetch_all(&state.db).await?;
    let base = state.config.api.public_base_url.trim_end_matches('/').to_string();
    Ok(Json(Value::Array(rows.into_iter().map(|r| json!({
        "token": r.0, "revision": r.1, "title": r.2, "createdAt": r.3.to_rfc3339(),
        "revokedAt": r.4.map(|t| t.to_rfc3339()), "path": format!("/m/{}", r.0), "url": format!("{base}/m/{}", r.0),
    })).collect())))
}

/// (token, revision, title, created_at, revoked_at)
type PublicationRow =
    (String, i64, String, chrono::DateTime<chrono::Utc>, Option<chrono::DateTime<chrono::Utc>>);

pub async fn revoke(
    State(state): State<Shared>,
    user: AuthUser,
    Path(token): Path<String>,
) -> ApiResult<StatusCode> {
    let r = sqlx::query("UPDATE publications SET revoked_at = now() WHERE token = $1 AND owner_id = $2 AND revoked_at IS NULL")
        .bind(&token).bind(&user.id).execute(&state.db).await?;
    if r.rows_affected() == 0 { Err(ApiError::not_found()) } else { Ok(StatusCode::NO_CONTENT) }
}

pub async fn public_map(State(state): State<Shared>, Path(token): Path<String>) -> ApiResult<Response> {
    if token.len() != 22 || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(ApiError::not_found());
    }
    let row: Option<(Value, Option<chrono::DateTime<chrono::Utc>>)> =
        sqlx::query_as("SELECT public_map, revoked_at FROM publications WHERE token = $1")
            .bind(&token)
            .fetch_optional(&state.db)
            .await?;
    let (map, revoked) = row.ok_or_else(ApiError::not_found)?;
    if revoked.is_some() {
        let mut r =
            ApiError::new(StatusCode::GONE, "not_found", "this map is no longer published").into_response();
        r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return Ok(r);
    }
    let etag =
        format!("\"{}\"", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&token.as_bytes()[..12]));
    let mut r = Json(map).into_response();
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_str(&format!("public, max-age={PUBLIC_MAX_AGE_S}")).unwrap(),
    );
    r.headers_mut().insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    Ok(r)
}
