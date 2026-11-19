//! Solvor hosted API (Phase 0 skeleton).
//!
//! Loads `config/<SOLVOR_ENV>.toml` (development | staging | production) and serves
//! `/healthz`. Later phases add auth, projects, job leases and publishing.

use std::{net::SocketAddr, path::PathBuf};

use anyhow::Context;
use axum::{Json, Router, routing::get};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
struct Config {
    environment: String,
    api: ApiConfig,
}

#[derive(Debug, Clone, Deserialize)]
struct ApiConfig {
    bind: String,
}

fn load_config() -> anyhow::Result<Config> {
    let env = std::env::var("SOLVOR_ENV").unwrap_or_else(|_| "development".into());
    if !["development", "staging", "production"].contains(&env.as_str()) {
        anyhow::bail!("SOLVOR_ENV must be development, staging or production (got {env})");
    }
    let dir = std::env::var_os("SOLVOR_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| "config".into());
    let path = dir.join(format!("{env}.toml"));
    let text = std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let cfg: Config = toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    anyhow::ensure!(cfg.environment == env, "{} declares environment {}", path.display(), cfg.environment);
    Ok(cfg)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = load_config()?;
    let env = cfg.environment.clone();
    let app = Router::new().route(
        "/healthz",
        get(move || {
            let env = env.clone();
            async move { Json(serde_json::json!({"status": "ok", "environment": env})) }
        }),
    );
    let addr: SocketAddr = cfg.api.bind.parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eprintln!("solvor-web-api ({}) listening on {addr}", cfg.environment);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_environment_configs_parse() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../config");
        for env in ["development", "staging", "production"] {
            let text = std::fs::read_to_string(dir.join(format!("{env}.toml"))).unwrap();
            let cfg: Config = toml::from_str(&text).unwrap();
            assert_eq!(cfg.environment, env);
            let _: SocketAddr = cfg.api.bind.parse().unwrap();
        }
    }
}
