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

    pub fn web_dir(&self) -> Option<PathBuf> {
        let d = std::env::var_os("SOLVOR_WEB_DIR")
            .map(PathBuf::from)
            .or_else(|| self.web.static_dir.as_ref().map(PathBuf::from))?;
        d.join("index.html").exists().then_some(d)
    }
}
