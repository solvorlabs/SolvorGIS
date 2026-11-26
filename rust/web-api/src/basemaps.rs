//! Hosted basemap files of a project (tile files the user brought): store, list, remove and
//! serve with HTTP Range. Files live under `<files root>/basemaps/<user>/<project>/<fileId>/`
//! and are only served to the project's owner. Areas for offline use are downloaded by the
//! desktop app, so the hosted service has no download route.
//!
//!   GET    /api/v1/projects/{pid}/basemaps
//!   POST   /api/v1/projects/{pid}/basemaps/import          { uploadId }
//!   DELETE /api/v1/projects/{pid}/basemaps/{fid}
//!   GET    /api/v1/projects/{pid}/basemaps/{fid}/{*file}   (Range)

use std::{
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};

use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use solvor_workspace_data::basemaps;

use crate::{
    Shared,
    auth::AuthUser,
    data::{MAX_RANGE, parse_range},
    error::{ApiError, ApiResult},
    userdata::{blocking, classify, files_root, owned, upload_dir},
};

fn root(state: &Shared, user: &AuthUser, pid: &str) -> ApiResult<PathBuf> {
    if !basemaps::valid_id(pid) {
        return Err(ApiError::bad_request("invalid project id"));
    }
    Ok(files_root(state).map_err(classify)?.join("basemaps").join(&user.id).join(pid))
}

pub async fn list(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let r = root(&state, &user, &pid)?;
    Ok(Json(serde_json::to_value(basemaps::list(&r)).map_err(ApiError::internal)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBody {
    pub upload_id: String,
}

pub async fn import(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(body): Json<ImportBody>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let r = root(&state, &user, &pid)?;
    let dir = upload_dir(&state, &user, &body.upload_id).map_err(classify)?;
    let f = blocking(move || {
        let file = std::fs::read_dir(&dir)?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_file())
            .ok_or_else(|| anyhow::anyhow!("upload is empty"))?;
        let f = basemaps::import_file(&file, &r)?;
        let _ = std::fs::remove_dir_all(&dir);
        Ok(f)
    })
    .await?;
    Ok(Json(serde_json::to_value(f).map_err(ApiError::internal)?))
}

pub async fn remove(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, fid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let r = root(&state, &user, &pid)?;
    let id = fid.clone();
    blocking(move || basemaps::remove(&r, &id)).await?;
    Ok(Json(json!({"removed": fid})))
}

pub async fn file(
    State(state): State<Shared>,
    user: AuthUser,
    Path((pid, fid, rel)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = owned(&state, &user, &pid).await {
        return e.into_response();
    }
    let path =
        match root(&state, &user, &pid).and_then(|r| basemaps::file_path(&r, &fid, &rel).map_err(classify)) {
            Ok(p) => p,
            Err(e) => return e.into_response(),
        };
    let Ok(meta) = std::fs::metadata(&path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let len = meta.len();
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).map(|h| parse_range(h, len));
    let (status, start, end) = match range {
        Some(Some(Ok((s, e)))) => (StatusCode::PARTIAL_CONTENT, s, e.min(s + MAX_RANGE - 1)),
        Some(Some(Err(()))) | Some(None) => {
            let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            r.headers_mut()
                .insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes */{len}")).unwrap());
            return r;
        }
        None => {
            if len > MAX_RANGE {
                return (StatusCode::RANGE_NOT_SATISFIABLE, "use range requests for large files")
                    .into_response();
            }
            (StatusCode::OK, 0, len.saturating_sub(1))
        }
    };
    let p2 = path.clone();
    let body = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(p2)?;
        f.seek(SeekFrom::Start(start))?;
        let mut buf = vec![0u8; (end + 1 - start) as usize];
        f.read_exact(&mut buf)?;
        Ok(buf)
    })
    .await;
    let Ok(Ok(bytes)) = body else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
    let ct = match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "json" => "application/json",
        "png" => "image/png",
        "pbf" => "application/x-protobuf",
        _ => "application/octet-stream",
    };
    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    h.insert(header::HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
    if status == StatusCode::PARTIAL_CONTENT {
        h.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{len}")).unwrap(),
        );
    }
    resp
}
