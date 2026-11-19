//! Solvor hosted API.
//!
//! Routes (JSON unless noted):
//!   POST /api/v1/auth/register | /login | /logout     GET /api/v1/auth/me
//!   GET  /api/v1/projects[?bbox=w,s,e,n]               POST /api/v1/projects
//!   GET|PUT|DELETE /api/v1/projects/{id}
//!   GET|POST /api/v1/projects/{id}/publications        DELETE /api/v1/publications/{token}
//!   GET  /api/v1/public/{token}            (no auth; 410 once unpublished)
//!   GET  /api/v1/catalog                   (no auth)
//!   POST /api/v1/query | /api/v1/features | /api/v1/elevation   (engine; auth)
//!   GET  /data/{path}                      (public data set files, HTTP Range)
//!   GET  /*                                (web app, SPA fallback)
//! Every mutating /api request must carry `X-Solvor-Request: 1` (CSRF guard; no CORS is
//! enabled, so cross-site pages cannot send it).

pub mod auth;
pub mod config;
pub mod data;
pub mod engine_routes;
pub mod error;
pub mod projects;
pub mod publish;

use std::sync::Arc;

use axum::{
    Router,
    extract::Request,
    http::{Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use sqlx::postgres::PgPoolOptions;
use tower_http::{
    limit::RequestBodyLimitLayer,
    services::{ServeDir, ServeFile},
};

pub use config::Config;
use solvor_gis_engine::dataset::DataSet;

pub struct AppState {
    pub config: Config,
    pub db: sqlx::PgPool,
    pub dataset: Arc<DataSet>,
}

pub type Shared = Arc<AppState>;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub async fn build_state(config: Config) -> anyhow::Result<Shared> {
    let url = std::env::var(&config.storage.database_url_env)
        .map_err(|_| anyhow::anyhow!("{} is not set", config.storage.database_url_env))?;
    let db = PgPoolOptions::new().max_connections(16).connect(&url).await?;
    MIGRATOR.run(&db).await?;
    let root = config.data_root()?;
    let ds = tokio::task::spawn_blocking(move || DataSet::open(root, true)).await??;
    eprintln!(
        "data set {} {} verified ({} files, {:.0} ms)",
        ds.0.id(),
        ds.0.version(),
        ds.1.files_checked,
        ds.1.millis
    );
    Ok(Arc::new(AppState { config, db, dataset: Arc::new(ds.0) }))
}

async fn csrf_guard(req: Request, next: Next) -> Response {
    let mutating = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if mutating
        && req.uri().path().starts_with("/api/")
        && req.headers().get("x-solvor-request").and_then(|v| v.to_str().ok()) != Some("1")
    {
        return error::ApiError::new(
            StatusCode::FORBIDDEN,
            "permission_denied",
            "missing X-Solvor-Request header",
        )
        .into_response();
    }
    next.run(req).await
}

pub fn router(state: Shared) -> Router {
    let api = Router::new()
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/me", get(auth::me))
        .route("/projects", get(projects::list).post(projects::create))
        .route("/projects/{id}", get(projects::get).put(projects::save).delete(projects::remove))
        .route("/projects/{id}/publications", get(publish::list).post(publish::create))
        .route("/publications/{token}", delete(publish::revoke))
        .route("/public/{token}", get(publish::public_map))
        .route("/catalog", get(engine_routes::catalog))
        .route("/query", post(engine_routes::query))
        .route("/features", post(engine_routes::features))
        .route("/elevation", post(engine_routes::elevation))
        .fallback(|| async { error::ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such API route") });

    let mut app = Router::new()
        .nest("/api/v1", api)
        .route("/data/{*path}", get(data::serve))
        .layer(middleware::from_fn(csrf_guard))
        .layer(RequestBodyLimitLayer::new(2 * 1024 * 1024))
        .with_state(state.clone());

    if let Some(dir) = state.config.web_dir() {
        let index = dir.join("index.html");
        app = app.fallback_service(ServeDir::new(&dir).fallback(ServeFile::new(index)));
    }
    app
}
