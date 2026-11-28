use std::path::PathBuf;

use anyhow::Context;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub environment: String,
    pub api: ApiConfig,
    pub storage: StorageConfig,
    #[serde(default)]
    pub data: DataConfig,
    #[serde(default)]
    pub web: WebConfig,
    #[serde(default)]
    pub services: ServicesConfig,
    #[serde(default)]
    pub jobs: JobsConfig,
    #[serde(default)]
    pub quotas: QuotasConfig,
}

/// Per-user limits on shared hosted resources (Phase 8). Refusals say which limit and how to
/// free room; nothing is deleted on the user's behalf.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct QuotasConfig {
    /// Queued and running analysis jobs at once.
    pub active_jobs_per_user: i64,
    /// Space taken by uploads not yet cleaned up.
    pub uploads_mb_per_user: u64,
    /// Datasets (imported, copied or derived layers) across all projects.
    pub datasets_per_user: i64,
}

impl Default for QuotasConfig {
    fn default() -> Self {
        Self { active_jobs_per_user: 20, uploads_mb_per_user: 2048, datasets_per_user: 1000 }
    }
}

/// Analysis job runner (Phase 3).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct JobsConfig {
    pub enabled: bool,
    pub interactive_workers: usize,
    pub slow_workers: usize,
    pub lease_secs: u64,
    pub cancel_grace_secs: u64,
    pub scratch_budget_mb: u64,
}

impl Default for JobsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interactive_workers: 2,
            slow_workers: 1,
            lease_secs: 30,
            cancel_grace_secs: 5,
            scratch_budget_mb: 4096,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ServicesConfig {
    /// Let users add services on loopback/private networks (development fixtures only).
    #[serde(default)]
    pub allow_private_hosts: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiConfig {
    pub bind: String,
    pub public_base_url: String,
    /// Mark session cookies `Secure` (true behind HTTPS).
    #[serde(default)]
    pub secure_cookies: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StorageConfig {
    pub object_store: String,
    pub database_url_env: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DataConfig {
    /// Data set directory (contains catalog.json). Relative paths resolve against the config dir.
    /// When unset, `SOLVOR_DATASET_DIR` or the current dev build under .build/datasets is used.
    pub dataset_dir: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WebConfig {
    /// Built web app to serve at `/` (SPA fallback to index.html).
    pub static_dir: Option<String>,
}

impl Config {
    pub fn load() -> anyhow::Result<(Self, PathBuf)> {
        let env = std::env::var("SOLVOR_ENV").unwrap_or_else(|_| "development".into());
        anyhow::ensure!(
            ["development", "staging", "production"].contains(&env.as_str()),
            "SOLVOR_ENV must be development, staging or production (got {env})"
        );
        let dir = std::env::var_os("SOLVOR_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| "config".into());
        let path = dir.join(format!("{env}.toml"));
        let text = std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        let cfg: Config = toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        anyhow::ensure!(
            cfg.environment == env,
            "{} declares environment {}",
            path.display(),
            cfg.environment
        );
        Ok((cfg, dir))
    }

    pub fn data_root(&self) -> anyhow::Result<PathBuf> {
        if let Some(d) = std::env::var_os("SOLVOR_DATASET_DIR") {
            return Ok(PathBuf::from(d));
        }
        if let Some(d) = &self.data.dataset_dir {
            return Ok(PathBuf::from(d));
        }
        solvor_gis_engine::dataset::dev_dataset_root(&std::env::current_dir()?, "solvor-delft").context(
            "no data set: set SOLVOR_DATASET_DIR or build one with pipelines/public-data/build_dataset.py",
        )
    }

    /// Root for user files (uploads, rasters, packages) from `storage.object_store` (file:// only).
    pub fn files_root(&self) -> anyhow::Result<PathBuf> {
        if let Some(d) = std::env::var_os("SOLVOR_FILES_DIR") {
            return Ok(PathBuf::from(d));
        }
        let p = self
            .storage
            .object_store
            .strip_prefix("file://")
            .context("only file:// object stores are supported in this version")?;
        Ok(PathBuf::from(p))
    }

    pub fn web_dir(&self) -> Option<PathBuf> {
        let d = std::env::var_os("SOLVOR_WEB_DIR")
            .map(PathBuf::from)
            .or_else(|| self.web.static_dir.as_ref().map(PathBuf::from))?;
        d.join("index.html").exists().then_some(d)
    }
}
