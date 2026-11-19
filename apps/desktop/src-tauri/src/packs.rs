//! Verified local pack entries served with HTTP Range semantics.
//!
//! A pack manifest lists entries `{id, path, bytes, sha256}`. Every entry is hashed at
//! load time; any mismatch aborts startup, so the renderer only ever sees verified bytes.
//! Requests resolve by manifest entry ID, never by filesystem path.

use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Upper bound for a single range response (protects renderer memory).
pub const MAX_RANGE_BYTES: u64 = 16 << 20;

#[derive(Debug, Deserialize)]
struct ManifestEntry {
    id: String,
    path: PathBuf,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    entries: Vec<ManifestEntry>,
}

#[derive(Debug, Clone)]
pub struct PackEntry {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Default)]
pub struct PackIndex {
    entries: HashMap<String, PackEntry>,
}

pub struct RangeResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub content_range: Option<String>,
    pub etag: String,
}

#[derive(Debug)]
pub enum RangeError {
    NotFound,
    Unsatisfiable(u64),
    Io(std::io::Error),
}

impl PackIndex {
    pub fn load_verified(manifest: &Path) -> Result<Self> {
        let base = manifest.parent().unwrap_or(Path::new("."));
        let m: Manifest = serde_json::from_str(&std::fs::read_to_string(manifest)?)?;
        let mut entries = HashMap::new();
        for e in m.entries {
            let path = if e.path.is_absolute() { e.path.clone() } else { base.join(&e.path) };
            let digest = sha256(&path).with_context(|| format!("hash {}", path.display()))?;
            let len = std::fs::metadata(&path)?.len();
            if digest != e.sha256 || len != e.bytes {
                bail!("pack entry {} failed verification ({} bytes, sha256 {digest})", e.id, len);
            }
            entries.insert(e.id, PackEntry { path, bytes: len, sha256: digest });
        }
        Ok(Self { entries })
    }

    pub fn ids(&self) -> Vec<String> {
        let mut v: Vec<_> = self.entries.keys().cloned().collect();
        v.sort();
        v
    }

    pub fn get(&self, id: &str) -> Option<&PackEntry> {
        self.entries.get(id)
    }

    pub fn read_range(&self, id: &str, range: Option<&str>) -> Result<RangeResponse, RangeError> {
        let e = self.entries.get(id).ok_or(RangeError::NotFound)?;
        let len = e.bytes;
        let etag = e.sha256[..16].to_string();
        let (start, end, partial) = match range.and_then(parse_range) {
            Some((s, end)) => {
                let end = end.unwrap_or(len.saturating_sub(1)).min(len.saturating_sub(1));
                if s >= len || s > end {
                    return Err(RangeError::Unsatisfiable(len));
                }
                (s, end.min(s + MAX_RANGE_BYTES - 1), true)
            }
            None => {
                if len > MAX_RANGE_BYTES {
                    // Never hand a whole large object to the renderer.
                    (0, MAX_RANGE_BYTES - 1, true)
                } else {
                    (0, len.saturating_sub(1), false)
                }
            }
        };
        let mut f = File::open(&e.path).map_err(RangeError::Io)?;
        f.seek(SeekFrom::Start(start)).map_err(RangeError::Io)?;
        let mut body = vec![0u8; (end - start + 1) as usize];
        f.read_exact(&mut body).map_err(RangeError::Io)?;
        Ok(RangeResponse {
            status: if partial { 206 } else { 200 },
            content_range: partial.then(|| format!("bytes {start}-{end}/{len}")),
            body,
            etag,
        })
    }
}

/// Parse a single `bytes=start-end` or `bytes=start-` range (suffix ranges unsupported).
fn parse_range(h: &str) -> Option<(u64, Option<u64>)> {
    let spec = h.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (s, e) = spec.split_once('-')?;
    let start = s.trim().parse().ok()?;
    let end = if e.trim().is_empty() { None } else { Some(e.trim().parse().ok()?) };
    Some((start, end))
}

fn sha256(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ranges() {
        assert_eq!(parse_range("bytes=0-1023"), Some((0, Some(1023))));
        assert_eq!(parse_range("bytes=500-"), Some((500, None)));
        assert_eq!(parse_range("bytes=0-1,4-5"), None);
        assert_eq!(parse_range("items=0-1"), None);
    }

    #[test]
    fn serves_partial_content_and_rejects_tampering() {
        let dir = std::env::temp_dir().join(format!("solvor-pack-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data: Vec<u8> = (0..10_000u32).map(|i| (i % 256) as u8).collect();
        std::fs::write(dir.join("a.bin"), &data).unwrap();
        let digest = sha256(&dir.join("a.bin")).unwrap();
        let manifest =
            serde_json::json!({"entries": [{"id": "a", "path": "a.bin", "bytes": 10_000, "sha256": digest}]});
        std::fs::write(dir.join("pack.json"), manifest.to_string()).unwrap();
        let idx = PackIndex::load_verified(&dir.join("pack.json")).unwrap();
        let r = idx.read_range("a", Some("bytes=100-199")).unwrap();
        assert_eq!(r.status, 206);
        assert_eq!(r.body, &data[100..200]);
        assert_eq!(r.content_range.as_deref(), Some("bytes 100-199/10000"));
        assert!(matches!(idx.read_range("a", Some("bytes=20000-")), Err(RangeError::Unsatisfiable(10_000))));
        assert!(matches!(idx.read_range("missing", None), Err(RangeError::NotFound)));
        std::fs::write(dir.join("a.bin"), b"tampered").unwrap();
        assert!(PackIndex::load_verified(&dir.join("pack.json")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
