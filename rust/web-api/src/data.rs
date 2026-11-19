//! Public data set delivery: only files listed in the signed catalog, with HTTP Range
//! (206/416), strong ETags from the catalog digest and immutable caching (versioned paths).

use std::io::{Read, Seek, SeekFrom};

use axum::{
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};

use crate::Shared;

pub const MAX_RANGE: u64 = 16 << 20;

pub(crate) fn parse_range(h: &str, len: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = h.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return Some(Err(()));
    }
    let (s, e) = spec.split_once('-')?;
    let r = if s.is_empty() {
        let n: u64 = e.parse().ok()?;
        if n == 0 {
            return Some(Err(()));
        }
        (len.saturating_sub(n), len - 1)
    } else {
        let start: u64 = s.parse().ok()?;
        let end = if e.is_empty() { len - 1 } else { e.parse::<u64>().ok()?.min(len - 1) };
        if start >= len || start > end {
            return Some(Err(()));
        }
        (start, end)
    };
    Some(Ok(r))
}

pub async fn serve(State(state): State<Shared>, Path(path): Path<String>, headers: HeaderMap) -> Response {
    // Paths are `<dataset id>/<version>/<file>` so caches never mix versions.
    let mut parts = path.splitn(3, '/');
    let (id, version, rel) =
        (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let ds = state.dataset.clone();
    if id != ds.id() || version != ds.version() {
        return (StatusCode::NOT_FOUND, "unknown data set version").into_response();
    }
    let Some((file, len, sha)) = ds.file(rel) else {
        return (StatusCode::NOT_FOUND, "not in catalog").into_response();
    };
    let etag = format!("\"{}\"", &sha[..20]);
    if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        return StatusCode::NOT_MODIFIED.into_response();
    }
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).map(|h| parse_range(h, len));
    let (status, start, end) = match range {
        Some(Some(Ok((s, e)))) => (StatusCode::PARTIAL_CONTENT, s, e.min(s + MAX_RANGE - 1)),
        Some(Some(Err(()))) | Some(None) => {
            let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            r.headers_mut()
                .insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes */{len}")).unwrap());
            return r;
        }
        None => (StatusCode::OK, 0, len.saturating_sub(1)),
    };
    let body = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(file)?;
        f.seek(SeekFrom::Start(start))?;
        let mut buf = vec![0u8; (end + 1 - start) as usize];
        f.read_exact(&mut buf)?;
        Ok(buf)
    })
    .await;
    let Ok(Ok(bytes)) = body else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
    let content_type = match rel.rsplit('.').next() {
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("pbf") => "application/x-protobuf",
        Some("tif") => "image/tiff",
        _ => "application/octet-stream",
    };
    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=31536000, immutable"));
    // Binary range objects must not be transformed (compressed) by intermediaries.
    h.insert(header::HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
    if status == StatusCode::PARTIAL_CONTENT {
        h.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{len}")).unwrap(),
        );
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::parse_range;

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-9", 100), Some(Ok((0, 9))));
        assert_eq!(parse_range("bytes=90-", 100), Some(Ok((90, 99))));
        assert_eq!(parse_range("bytes=-10", 100), Some(Ok((90, 99))));
        assert_eq!(parse_range("bytes=100-", 100), Some(Err(())));
        assert_eq!(parse_range("bytes=0-1,5-6", 100), Some(Err(())));
        assert_eq!(parse_range("items=0-1", 100), None);
    }
}
