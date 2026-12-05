//! Public data set delivery: only files listed in the signed catalog, with HTTP Range
//! (206/416), strong ETags from the catalog digest and immutable caching (versioned paths).

use std::{
    cell::RefCell,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;

use crate::Shared;

pub const MAX_RANGE: u64 = 16 << 20;
const MAX_ASSET_FILES: usize = 16;
const MAX_ASSET_BYTES: usize = 2 << 20;

thread_local! {
    // A map load typically makes many range reads from the same immutable archive. Keep one
    // handle per blocking worker so reads never need to share or lock a file cursor.
    static TILE_ARCHIVE: RefCell<Option<(PathBuf, File)>> = const { RefCell::new(None) };
}

#[derive(Deserialize)]
pub struct AssetQuery {
    files: String,
}

/// Return catalog-listed map assets in request order, each preceded by its little-endian u32
/// length. Keep the ordinary data endpoint available for independent reads and browser caching.
pub async fn map_assets(
    State(state): State<Shared>,
    Path((id, version)): Path<(String, String)>,
    Query(query): Query<AssetQuery>,
) -> Response {
    let ds = &state.dataset;
    if id != ds.id() || version != ds.version() {
        return (StatusCode::NOT_FOUND, "unknown data set version").into_response();
    }
    let glyph_prefix = ds.catalog["glyphs"]
        .as_str()
        .and_then(|s| s.split_once("{fontstack}"))
        .filter(|(prefix, tail)| !prefix.is_empty() && *tail == "/{range}.pbf")
        .map(|(prefix, _)| prefix);
    let sprite_prefix = ds.catalog["sprite"].as_str().filter(|prefix| !prefix.is_empty());
    let mut files = Vec::new();
    let mut bytes = 0usize;
    for rel in query.files.split('\n') {
        let glyph = glyph_prefix
            .and_then(|prefix| rel.strip_prefix(prefix))
            .and_then(|s| s.split_once('/'))
            .is_some_and(|(font, file)| {
                !font.is_empty()
                    && file.strip_suffix(".pbf").and_then(|s| s.split_once('-')).is_some_and(
                        |(first, last)| {
                            !first.is_empty()
                                && !last.is_empty()
                                && first.bytes().chain(last.bytes()).all(|b| b.is_ascii_digit())
                        },
                    )
            });
        let sprite = sprite_prefix
            .and_then(|prefix| rel.strip_prefix(prefix))
            .is_some_and(|ext| matches!(ext, ".json" | ".png" | "@2x.json" | "@2x.png"));
        if !glyph && !sprite {
            return (StatusCode::BAD_REQUEST, "invalid map asset").into_response();
        }
        let Some((file, len, _)) = ds.file(rel) else {
            return (StatusCode::NOT_FOUND, "map asset not in catalog").into_response();
        };
        if files.len() == MAX_ASSET_FILES || len > (MAX_ASSET_BYTES - bytes) as u64 {
            return (StatusCode::PAYLOAD_TOO_LARGE, "map asset batch is too large").into_response();
        }
        files.push((file, len as usize));
        bytes += len as usize;
    }
    let body = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
        let mut buf = Vec::with_capacity(bytes + files.len() * 4);
        for (file, len) in files {
            buf.extend_from_slice(&(len as u32).to_le_bytes());
            let start = buf.len();
            buf.resize(start + len, 0);
            File::open(file)?.read_exact(&mut buf[start..])?;
        }
        Ok(buf)
    })
    .await;
    let Ok(Ok(body)) = body else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            (header::HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        body,
    )
        .into_response()
}

fn read_range(path: PathBuf, start: u64, bytes: usize, cache_archive: bool) -> std::io::Result<Vec<u8>> {
    fn read(file: &mut File, start: u64, bytes: usize) -> std::io::Result<Vec<u8>> {
        file.seek(SeekFrom::Start(start))?;
        let mut buf = vec![0u8; bytes];
        file.read_exact(&mut buf)?;
        Ok(buf)
    }

    if !cache_archive {
        return read(&mut File::open(path)?, start, bytes);
    }
    TILE_ARCHIVE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_none_or(|(cached_path, _)| *cached_path != path) {
            let file = File::open(&path)?;
            *slot = Some((path, file));
        }
        let (_, file) = slot.as_mut().expect("archive opened");
        let result = read(file, start, bytes);
        if result.is_err() {
            *slot = None;
        }
        result
    })
}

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
    let cache_archive = status == StatusCode::PARTIAL_CONTENT && rel.ends_with(".pmtiles");
    let body = tokio::task::spawn_blocking(move || {
        read_range(file, start, (end + 1 - start) as usize, cache_archive)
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
