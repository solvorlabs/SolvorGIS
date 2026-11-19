//! Content-addressed, immutable blob store (sha256, two-level fan-out), shared by every project
//! on a device (desktop workspace `blobs/sha256`) or by every user (hosted data directory).
//! Identical files are stored once; that is the deduplication that offline packages rely on.

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct Blobs {
    root: PathBuf,
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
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

pub fn valid_digest(d: &str) -> bool {
    d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Blobs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn path(&self, sha: &str) -> Result<PathBuf> {
        if !valid_digest(sha) {
            bail!("invalid sha256 digest {sha}");
        }
        Ok(self.root.join(&sha[..2]).join(&sha[2..4]).join(sha))
    }
    pub fn has(&self, sha: &str) -> bool {
        self.path(sha).map(|p| p.is_file()).unwrap_or(false)
    }
    /// Scratch directory on the same volume (atomic renames into the store).
    pub fn tmp_dir(&self) -> Result<PathBuf> {
        let d = self.root.join("tmp");
        fs::create_dir_all(&d)?;
        Ok(d)
    }
    pub fn tmp_path(&self, hint: &str) -> Result<PathBuf> {
        Ok(self.tmp_dir()?.join(format!("{}-{hint}", ulid::Ulid::generate())))
    }

    /// Move a finished file into the store (or drop it if the content already exists).
    /// Returns (sha256, bytes, final path).
    pub fn put_file(&self, file: &Path) -> Result<(String, u64, PathBuf)> {
        let sha = sha256_file(file)?;
        let bytes = fs::metadata(file)?.len();
        let dst = self.path(&sha)?;
        if dst.is_file() {
            let _ = fs::remove_file(file);
        } else {
            fs::create_dir_all(dst.parent().expect("fan-out dir"))?;
            if fs::rename(file, &dst).is_err() {
                fs::copy(file, &dst)?;
                let _ = fs::remove_file(file);
            }
        }
        Ok((sha, bytes, dst))
    }

    /// Store a file whose digest is already known and verified.
    pub fn put_verified(&self, file: &Path, sha: &str) -> Result<PathBuf> {
        let dst = self.path(sha)?;
        if dst.is_file() {
            let _ = fs::remove_file(file);
            return Ok(dst);
        }
        fs::create_dir_all(dst.parent().expect("fan-out dir"))?;
        if fs::rename(file, &dst).is_err() {
            fs::copy(file, &dst)?;
            let _ = fs::remove_file(file);
        }
        Ok(dst)
    }

    pub fn put_bytes(&self, data: &[u8]) -> Result<(String, PathBuf)> {
        let tmp = self.tmp_path("bytes")?;
        fs::File::create(&tmp)?.write_all(data)?;
        let (sha, _, p) = self.put_file(&tmp)?;
        Ok((sha, p))
    }

    /// Re-hash a blob; false when it is missing or corrupt.
    pub fn verify(&self, sha: &str) -> bool {
        self.path(sha).ok().and_then(|p| sha256_file(&p).ok()).is_some_and(|d| d == sha)
    }

    /// Total bytes and file count of the store (excluding scratch).
    pub fn usage(&self) -> (u64, usize) {
        let mut bytes = 0;
        let mut files = 0;
        if let Ok(a) = fs::read_dir(&self.root) {
            for a in a.flatten().filter(|e| e.file_name() != "tmp") {
                for b in fs::read_dir(a.path()).into_iter().flatten().flatten() {
                    for c in fs::read_dir(b.path()).into_iter().flatten().flatten() {
                        if let Ok(m) = c.metadata() {
                            bytes += m.len();
                            files += 1;
                        }
                    }
                }
            }
        }
        (bytes, files)
    }

    pub fn remove(&self, sha: &str) -> Result<()> {
        let p = self.path(sha)?;
        if p.exists() {
            fs::remove_file(p)?;
        }
        Ok(())
    }
}
