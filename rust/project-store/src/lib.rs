//! Desktop project storage.
//!
//! Phase 0 establishes the per-user workspace layout and the content-addressed blob
//! path scheme that later phases build on (SQLite metadata, GeoPackage working
//! copies, digest-addressed assets, job scratch). Scratch disposal rules are
//! documented in docs/decisions/0007-scratch-and-recovery.md.

pub mod local;
pub mod migrate;

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Directories inside a Solvor workspace root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceLayout {
    pub root: PathBuf,
}

impl WorkspaceLayout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    /// Project metadata stores (`<id>/project.sqlite`).
    pub fn projects(&self) -> PathBuf {
        self.root.join("projects")
    }
    /// Immutable, digest-addressed asset blobs shared across projects.
    pub fn blobs(&self) -> PathBuf {
        self.root.join("blobs").join("sha256")
    }
    /// Installed data and tool packs (verified, versioned).
    pub fn packs(&self) -> PathBuf {
        self.root.join("packs")
    }
    /// Evictable streaming cache (LRU, unpinned entries only).
    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }
    /// Per-job scratch; deleted when the job reaches a terminal state.
    pub fn scratch(&self) -> PathBuf {
        self.root.join("scratch")
    }
    pub fn all_dirs(&self) -> [PathBuf; 5] {
        [self.projects(), self.blobs(), self.packs(), self.cache(), self.scratch()]
    }
    /// Path of a blob with the given lowercase hex SHA-256 digest (two-level fan-out).
    pub fn blob_path(&self, sha256_hex: &str) -> Result<PathBuf, StoreError> {
        if sha256_hex.len() != 64
            || !sha256_hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(StoreError::InvalidDigest(sha256_hex.to_string()));
        }
        Ok(self.blobs().join(&sha256_hex[..2]).join(&sha256_hex[2..4]).join(sha256_hex))
    }
    pub fn create(&self) -> std::io::Result<()> {
        for d in self.all_dirs() {
            std::fs::create_dir_all(d)?;
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("invalid sha256 digest: {0}")]
    InvalidDigest(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Stream a file through SHA-256 without loading it into memory.
pub fn digest_file(path: &Path) -> Result<String, StoreError> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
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
    fn blob_paths_fan_out_and_reject_bad_digests() {
        let ws = WorkspaceLayout::new("/ws");
        let d = "ab".repeat(32);
        let p = ws.blob_path(&d).unwrap();
        assert!(p.ends_with(Path::new("sha256/ab/ab").join(&d)));
        assert!(ws.blob_path("xyz").is_err());
        assert!(ws.blob_path(&"AB".repeat(32)).is_err());
    }

    #[test]
    fn digest_matches_known_value() {
        let dir = std::env::temp_dir().join(format!("solvor-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("abc.txt");
        std::fs::write(&f, b"abc").unwrap();
        assert_eq!(
            digest_file(&f).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
