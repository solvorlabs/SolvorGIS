//! Published public data sets: signature + digest verification and logical-ID resolution.
//! Desktop and hosted adapters resolve datasets through this one type.

use std::{
    collections::HashMap,
    io::Read,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Trusted data set signing key (pipelines/public-data/dataset-signing-key.pub).
pub const TRUSTED_KEY: &str = include_str!("../../../pipelines/public-data/dataset-signing-key.pub");

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyReport {
    pub signature_ok: bool,
    pub files_checked: usize,
    pub bytes_checked: u64,
    pub millis: f64,
}

#[derive(Debug, Clone)]
pub struct DataSet {
    pub root: PathBuf,
    pub catalog: Value,
    /// Catalog path → (absolute path, bytes, sha256).
    files: HashMap<String, FileEntry>,
    /// "signed" (build signature verified) or "package" (files verified against a package manifest).
    pub trust: &'static str,
}

type FileEntry = (PathBuf, u64, String);

pub enum Resolved {
    Features { gpkg: PathBuf, layer: String },
    Elevation { raster: PathBuf },
}

fn canonical(catalog: &Value) -> Vec<u8> {
    let mut body = catalog.clone();
    body.as_object_mut().map(|o| o.remove("signature"));
    // serde_json maps are sorted (no preserve_order), matching json.dumps(sort_keys=True).
    let s = serde_json::to_string(&body).expect("serializable");
    s.into_bytes()
}

impl DataSet {
    /// Open a data set directory (containing catalog.json). Verifies the Ed25519 signature
    /// against `TRUSTED_KEY`; with `verify_files` also checks every file's size and SHA-256.
    pub fn open(root: impl Into<PathBuf>, verify_files: bool) -> Result<(Self, VerifyReport)> {
        let t0 = std::time::Instant::now();
        let root = root.into();
        let text = std::fs::read_to_string(root.join("catalog.json")).context("read catalog.json")?;
        let catalog: Value = serde_json::from_str(&text)?;
        let errors = solvor_contracts::validate("catalog.schema.json", &catalog);
        if !errors.is_empty() {
            bail!("catalog.json is invalid: {}", errors.join("; "));
        }
        verify_signature(&catalog)?;
        let mut files = HashMap::new();
        for f in catalog["files"].as_array().into_iter().flatten() {
            let path = f["path"].as_str().unwrap_or_default().to_string();
            files.insert(
                path.clone(),
                (
                    root.join(&path),
                    f["bytes"].as_u64().unwrap_or(0),
                    f["sha256"].as_str().unwrap_or("").to_string(),
                ),
            );
        }
        let bytes = if verify_files { verify_catalog_files(&files)? } else { 0 };
        let report = VerifyReport {
            signature_ok: true,
            files_checked: if verify_files { files.len() } else { 0 },
            bytes_checked: bytes,
            millis: t0.elapsed().as_secs_f64() * 1000.0,
        };
        Ok((Self { root, catalog, files, trust: "signed" }, report))
    }

    /// An offline package: an unsigned catalog subset whose files were verified (sha256) against
    /// the package manifest on install and live in the content-addressed blob store.
    pub fn from_package(
        root: impl Into<PathBuf>,
        catalog: Value,
        files: HashMap<String, PathBuf>,
    ) -> Result<Self> {
        let mut body = catalog.clone();
        if let Some(o) = body.as_object_mut() {
            o.remove("signature");
        }
        let errors = solvor_contracts::validate("catalog.schema.json", &catalog);
        if !errors.is_empty() {
            bail!("package catalog is invalid: {}", errors.join("; "));
        }
        let mut map = HashMap::new();
        for f in catalog["files"].as_array().into_iter().flatten() {
            let path = f["path"].as_str().unwrap_or_default().to_string();
            let full =
                files.get(&path).cloned().ok_or_else(|| anyhow!("package file {path} is not installed"))?;
            map.insert(
                path,
                (full, f["bytes"].as_u64().unwrap_or(0), f["sha256"].as_str().unwrap_or("").to_string()),
            );
        }
        Ok(Self { root: root.into(), catalog, files: map, trust: "package" })
    }

    /// Catalog paths of every file in the data set.
    pub fn paths(&self) -> Vec<String> {
        let mut v: Vec<String> = self.files.keys().cloned().collect();
        v.sort();
        v
    }

    pub fn id(&self) -> &str {
        self.catalog["id"].as_str().unwrap_or_default()
    }

    pub fn version(&self) -> &str {
        self.catalog["version"].as_str().unwrap_or_default()
    }

    /// Resolve a relative path *listed in the catalog* to a file under the root.
    /// Anything not listed (or attempting traversal) is refused.
    pub fn file(&self, rel: &str) -> Option<(PathBuf, u64, &str)> {
        let rel = rel.trim_start_matches('/');
        if Path::new(rel).components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        let (full, len, sha) = self.files.get(rel)?;
        Some((full.clone(), *len, sha))
    }

    pub fn dataset(&self, logical_id: &str) -> Option<&Value> {
        self.catalog["datasets"].as_array()?.iter().find(|d| d["logicalId"] == logical_id)
    }

    pub fn resolve(&self, logical_id: &str) -> Result<Resolved> {
        let d = self.dataset(logical_id).ok_or_else(|| anyhow!("unknown dataset {logical_id}"))?;
        if let Some(f) = d.get("features") {
            let rel = f["path"].as_str().unwrap_or_default();
            let (path, ..) = self.file(rel).ok_or_else(|| anyhow!("feature store {rel} not in catalog"))?;
            return Ok(Resolved::Features {
                gpkg: path,
                layer: f["layer"].as_str().unwrap_or_default().into(),
            });
        }
        if let Some(r) = d.get("raster") {
            let rel = r["path"].as_str().unwrap_or_default();
            let (path, ..) = self.file(rel).ok_or_else(|| anyhow!("raster {rel} not in catalog"))?;
            return Ok(Resolved::Elevation { raster: path });
        }
        bail!("dataset {logical_id} is not queryable")
    }

    /// First elevation dataset in the catalog.
    pub fn elevation_raster(&self) -> Option<PathBuf> {
        let d = self.catalog["datasets"].as_array()?.iter().find(|d| d["kind"] == "elevation")?;
        match self.resolve(d["logicalId"].as_str()?).ok()? {
            Resolved::Elevation { raster } => Some(raster),
            _ => None,
        }
    }

    pub fn is_public_dataset(&self, logical_id: &str) -> bool {
        self.dataset(logical_id).is_some()
    }
}

pub fn verify_signature(catalog: &Value) -> Result<()> {
    let sig = catalog.get("signature").ok_or_else(|| anyhow!("catalog is not signed"))?;
    let trusted = TRUSTED_KEY.trim();
    if sig["publicKey"].as_str() != Some(trusted) {
        bail!("catalog is not signed by the trusted data set key");
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let key_bytes: [u8; 32] = b64.decode(trusted)?.try_into().map_err(|_| anyhow!("bad public key"))?;
    let sig_bytes: [u8; 64] = b64
        .decode(sig["value"].as_str().unwrap_or_default())?
        .try_into()
        .map_err(|_| anyhow!("bad signature length"))?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key_bytes)?;
    key.verify_strict(&canonical(catalog), &ed25519_dalek::Signature::from_bytes(&sig_bytes))
        .map_err(|_| anyhow!("catalog signature is INVALID"))
}

fn verify_catalog_files(files: &HashMap<String, FileEntry>) -> Result<u64> {
    let bytes = files.values().map(|(_, bytes, _)| bytes).sum();
    let available = std::thread::available_parallelism().map_or(1, usize::from);
    let workers = files.len().min(available).min(4);
    if workers < 2 || bytes < 32 << 20 {
        verify_files(files.iter())?;
    } else {
        // Use a few readers for large packs. Distribute the largest files first so the
        // feature store and search index are normally hashed by separate readers.
        let mut ordered: Vec<_> = files.iter().collect();
        ordered.sort_unstable_by_key(|(_, (_, len, _))| std::cmp::Reverse(*len));
        let verify_group = |offset| verify_files(ordered.iter().copied().skip(offset).step_by(workers));
        std::thread::scope(|scope| -> Result<()> {
            let mut readers = Vec::with_capacity(workers - 1);
            for offset in 1..workers {
                match std::thread::Builder::new().spawn_scoped(scope, move || verify_group(offset)) {
                    Ok(reader) => readers.push(reader),
                    Err(_) => verify_group(offset)?,
                }
            }
            verify_group(0)?;
            for reader in readers {
                reader.join().map_err(|_| anyhow!("data file verification stopped unexpectedly"))??;
            }
            Ok(())
        })?;
    }
    Ok(bytes)
}

fn verify_files<'a>(files: impl Iterator<Item = (&'a String, &'a FileEntry)>) -> Result<()> {
    let mut buffer = vec![0u8; 1 << 20];
    for (path, (full, len, sha)) in files {
        let meta = std::fs::metadata(full).with_context(|| format!("missing data file {path}"))?;
        if meta.len() != *len || sha256(full, &mut buffer)? != *sha {
            bail!("data file {path} failed verification");
        }
    }
    Ok(())
}

fn sha256(path: &Path, buf: &mut [u8]) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    loop {
        let n = f.read(buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Locate the current data set build (`.build/datasets/<id>/<current>`), used by dev runs and tests.
pub fn dev_dataset_root(repo_root: &Path, id: &str) -> Option<PathBuf> {
    let base = repo_root.join(".build").join("datasets").join(id);
    let v = std::fs::read_to_string(base.join("current")).ok()?;
    let p = base.join(v.trim());
    p.join("catalog.json").exists().then_some(p)
}
