//! `solvor-web-api`: hosted API, public viewer endpoints and web app.
//! Config: `config/<SOLVOR_ENV>.toml`; database URL from the variable it names.

use std::net::SocketAddr;

use solvor_web_api::{Config, build_state, router};

fn main() -> anyhow::Result<()> {
    // `--analysis-worker <dir>`: run one staged analysis job and exit (the job runner starts this
    // executable as an isolated worker process).
    if let Some(code) = solvor_workspace_data::jobs::worker::maybe_worker() {
        std::process::exit(code);
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    // `migrate`: apply database migrations with the URL in SOLVOR_MIGRATION_DATABASE_URL (the
    // schema owner), then exit. Used by deployments whose service account has no DDL rights.
    if std::env::args().nth(1).as_deref() == Some("migrate") {
        return rt.block_on(migrate());
    }
    rt.block_on(serve())
}

async fn migrate() -> anyhow::Result<()> {
    let url = std::env::var("SOLVOR_MIGRATION_DATABASE_URL")
        .map_err(|_| anyhow::anyhow!("SOLVOR_MIGRATION_DATABASE_URL is not set"))?;
    let db = sqlx::postgres::PgPoolOptions::new().max_connections(1).connect(&url).await?;
    solvor_web_api::MIGRATOR.run(&db).await?;
    eprintln!("migrations applied ({} known)", solvor_web_api::MIGRATOR.iter().count());
    Ok(())
}

async fn serve() -> anyhow::Result<()> {
    let (cfg, _dir) = Config::load()?;
    let addr: SocketAddr = cfg.api.bind.parse()?;
    let env = cfg.environment.clone();
    let state = build_state(cfg).await?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eprintln!("solvor-web-api ({env}) listening on http://{addr}");
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use solvor_web_api::Config;

    #[test]
    fn all_environment_configs_parse() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../config");
        for env in ["development", "staging", "production"] {
            let text = std::fs::read_to_string(dir.join(format!("{env}.toml"))).unwrap();
            let cfg: Config = toml::from_str(&text).unwrap();
            assert_eq!(cfg.environment, env);
            let _: std::net::SocketAddr = cfg.api.bind.parse().unwrap();
            if env != "development" {
                assert!(cfg.api.secure_cookies, "{env} must use Secure cookies");
            }
        }
    }

    /// The single-VM deployment config (infra/vm) parses and serves only through the edge.
    #[test]
    fn vm_config_parses() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../infra/vm/production.toml");
        let cfg: Config = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(cfg.environment, "production");
        let addr: std::net::SocketAddr = cfg.api.bind.parse().unwrap();
        assert!(addr.ip().is_loopback(), "the API must listen on loopback behind Caddy");
        assert!(cfg.api.secure_cookies);
        assert!(cfg.storage.object_store.starts_with("file://"));
        assert!(!cfg.services.allow_private_hosts);
    }
}
