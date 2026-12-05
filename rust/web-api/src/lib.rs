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
//!   /api/v1/tools, /projects/{id}/jobs, /jobs/{id}, /chains/{id}, recipes (see `jobs`)
//!   /projects/{id}/location/{info,search,reverse}, /location/coordinates,
//!   /projects/{id}/routing/{route,optimize}            (see `location`)
//!   /projects/{id}/cartography/*, /layouts/{lid}/*      (see `cartography`)
//!   GET  /data/{path}                      (public data set files, HTTP Range)
//!   GET  /*                                (web app, SPA fallback)
//! Every mutating /api request must carry `X-Solvor-Request: 1` (CSRF guard; no CORS is
//! enabled, so cross-site pages cannot send it).

pub mod auth;
pub mod basemaps;
pub mod cartography;
pub mod config;
pub mod data;
pub mod engine_routes;
pub mod eo;
pub mod error;
pub mod jobs;
pub mod location;
pub mod metrics;
pub mod projects;
pub mod publish;
pub mod userdata;

use std::sync::{Arc, OnceLock};

use axum::{
    Router,
    body::Bytes,
    extract::Request,
    http::{Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use sqlx::postgres::PgPoolOptions;
use tower::Layer;
use tower_http::{
    compression::CompressionLayer,
    limit::RequestBodyLimitLayer,
    services::{ServeDir, ServeFile},
};

pub use config::Config;
use solvor_gis_engine::dataset::DataSet;

pub struct AppState {
    pub config: Config,
    pub db: sqlx::PgPool,
    pub dataset: Arc<DataSet>,
    catalog_json: Bytes,
    /// Metadata derived from the signed public DEMs, which are fixed for this server instance.
    public_elevation: OnceLock<Vec<solvor_workspace_data::terrain::ElevationSource>>,
    pub jobs: jobs::Jobs,
    /// Search index, routing worker and population product of the data set.
    pub location: solvor_workspace_data::location::ServiceCache,
}

impl AppState {
    /// State with the job store; starts the job runner when `[jobs] enabled` (the default).
    /// Must be called inside a Tokio runtime.
    pub fn new(config: Config, db: sqlx::PgPool, dataset: Arc<DataSet>) -> anyhow::Result<Shared> {
        let catalog_json = Bytes::from(serde_json::to_vec(&dataset.catalog)?);
        let jobs = jobs::Jobs::start(&config, &db, &dataset)?;
        Ok(Arc::new(AppState {
            config,
            db,
            dataset,
            catalog_json,
            public_elevation: OnceLock::new(),
            jobs,
            location: Default::default(),
        }))
    }
}

pub type Shared = Arc<AppState>;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub async fn build_state(config: Config) -> anyhow::Result<Shared> {
    let url = std::env::var(&config.storage.database_url_env)
        .map_err(|_| anyhow::anyhow!("{} is not set", config.storage.database_url_env))?;
    // Signature and file checks use the filesystem only and can run with the database checks.
    let root = config.data_root();
    let dataset = tokio::task::spawn_blocking(move || DataSet::open(root?, true));
    let db = PgPoolOptions::new().max_connections(16).connect(&url).await?;
    // Staging and production run migrations as a separate step with the schema owner's
    // credentials (`solvor-web-api migrate`); the service account cannot change the schema.
    if std::env::var_os("SOLVOR_SKIP_MIGRATIONS").is_none() {
        MIGRATOR.run(&db).await?;
    } else {
        let applied: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations WHERE success")
            .fetch_one(&db)
            .await
            .map_err(|e| {
                anyhow::anyhow!("the database has not been migrated (run `solvor-web-api migrate`): {e}")
            })?;
        anyhow::ensure!(
            applied as usize >= MIGRATOR.iter().count(),
            "the database is at migration {applied} of {}: run `solvor-web-api migrate` first",
            MIGRATOR.iter().count()
        );
    }
    let ds = dataset.await??;
    eprintln!(
        "data set {} {} verified ({} files, {:.0} ms)",
        ds.0.id(),
        ds.0.version(),
        ds.1.files_checked,
        ds.1.millis
    );
    AppState::new(config, db, Arc::new(ds.0))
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
        .route("/metrics", get(metrics::metrics))
        .route("/projects", get(projects::list).post(projects::create))
        .route("/projects/{id}", get(projects::get).put(projects::save).delete(projects::remove))
        .route("/projects/{id}/bootstrap", get(projects::bootstrap))
        .route("/projects/{id}/publications", get(publish::list).post(publish::create))
        .route("/publications/{token}", delete(publish::revoke))
        .route("/public/{token}", get(publish::public_map))
        .route("/catalog", get(engine_routes::catalog))
        .route("/query", post(engine_routes::query))
        .route("/features", post(engine_routes::features))
        .route("/elevation", post(engine_routes::elevation))
        // User data, services and packages.
        .route("/projects/{pid}/basemaps", get(basemaps::list))
        .route("/projects/{pid}/basemaps/import", post(basemaps::import))
        .route("/projects/{pid}/basemaps/{fid}", delete(basemaps::remove))
        .route("/projects/{pid}/basemaps/{fid}/{*file}", get(basemaps::file))
        .route("/projects/{pid}/datasets", get(userdata::list))
        .route("/projects/{pid}/datasets/import", post(userdata::import_upload))
        .route("/projects/{pid}/datasets/import-url", post(userdata::import_url))
        .route("/projects/{pid}/datasets/copy-public", post(userdata::copy_public))
        .route(
            "/projects/{pid}/datasets/{id}",
            get(userdata::get_one).patch(userdata::rename).delete(userdata::remove),
        )
        .route("/projects/{pid}/datasets/{id}/geojson", get(userdata::geojson))
        .route("/projects/{pid}/datasets/{id}/tiles/{z}/{x}/{y}", get(userdata::tile))
        .route("/projects/{pid}/datasets/{id}/table", post(userdata::table))
        .route("/projects/{pid}/datasets/{id}/select", post(userdata::select))
        .route("/projects/{pid}/datasets/{id}/edit", post(userdata::apply_edit))
        .route("/projects/{pid}/datasets/{id}/undo", post(userdata::undo))
        .route("/projects/{pid}/datasets/{id}/redo", post(userdata::redo))
        .route("/projects/{pid}/datasets/{id}/history", get(userdata::history))
        .route("/projects/{pid}/datasets/{id}/validate", post(userdata::validate))
        .route("/projects/{pid}/datasets/{id}/reproject", post(userdata::reproject))
        .route("/projects/{pid}/datasets/{id}/export", post(userdata::export_file))
        .route("/projects/{pid}/datasets/{id}/refresh", post(userdata::refresh))
        .route("/projects/{pid}/datasets/{id}/schedule", post(userdata::schedule))
        .route("/projects/{pid}/refresh-due", post(userdata::refresh_due))
        .route("/projects/{pid}/services", post(userdata::add))
        .route("/services/capabilities", post(userdata::capabilities))
        .route("/services/stac/search", post(userdata::stac_search))
        .route("/projects/{pid}/packages", get(userdata::list_packages).post(userdata::build_package))
        .route("/projects/{pid}/packages/estimate", post(userdata::estimate))
        .route("/packages/{token}", get(userdata::get_package).delete(userdata::delete_package))
        .route("/packages/{token}/files/{sha}", get(userdata::package_file))
        .route("/packages/{token}/container", get(userdata::package_container))
        // Analysis jobs, chains and recipes.
        .route("/tools", get(jobs::catalogue))
        .route("/projects/{pid}/jobs", get(jobs::list).post(jobs::submit))
        .route("/jobs/{id}", get(jobs::get))
        .route("/jobs/{id}/cancel", post(jobs::cancel))
        .route("/jobs/{id}/retry", post(jobs::retry))
        .route("/chains/{id}", get(jobs::chain))
        .route("/projects/{pid}/recipes", get(jobs::recipes).post(jobs::save_recipe))
        .route("/recipes/{id}", delete(jobs::delete_recipe))
        .route("/recipes/{id}/replay", post(jobs::replay))
        // Imagery, pixel values, time, weather and georeferencing.
        .route("/projects/{pid}/datasets/{id}/value", get(eo::value))
        .route("/projects/{pid}/datasets/{id}/time", put(eo::set_time))
        .route("/projects/{pid}/datasets/{id}/pixels.png", get(eo::pixels))
        .route("/projects/{pid}/stac/materialize", post(eo::materialize))
        .route("/projects/{pid}/eo/elevation", post(eo::elevation))
        .route("/projects/{pid}/stac/offline", post(eo::offline))
        .route("/projects/{pid}/weather/ghcn", post(eo::ghcn))
        .route("/georef/fit", post(eo::georef_fit))
        .route("/time/frames", get(eo::frames))
        // Elevation sources, profiles and terrain tiles.
        .route("/projects/{pid}/elevation/sources", get(eo::terrain_sources))
        .route("/projects/{pid}/elevation/profile", post(eo::terrain_profile))
        .route("/projects/{pid}/elevation/terrain/{source}/{z}/{x}/{y}", get(eo::terrain_tile))
        // Search, coordinates and routing.
        .route("/projects/{pid}/location/info", get(location::info))
        .route("/projects/{pid}/location/search", get(location::search))
        .route("/projects/{pid}/location/reverse", get(location::reverse))
        .route("/location/coordinates", post(location::coordinates))
        .route("/projects/{pid}/routing/route", post(location::route))
        .route("/projects/{pid}/routing/optimize", post(location::optimize))
        // Cartography, charts and print
        .route("/projects/{pid}/cartography/summary", post(cartography::summary))
        .route("/projects/{pid}/cartography/aggregate", post(cartography::aggregate))
        .layer(RequestBodyLimitLayer::new(2 * 1024 * 1024))
        .fallback(|| async { error::ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such API route") });

    // Uploads have their own, larger limit (checked again while streaming to disk).
    let uploads = Router::new()
        .route("/uploads", post(userdata::upload))
        .layer(axum::extract::DefaultBodyLimit::disable())
        .layer(RequestBodyLimitLayer::new(userdata::MAX_UPLOAD_BYTES as usize + (1 << 20)));

    // Print previews and exports may carry the on-screen basemap as an image.
    let print = Router::new()
        .route("/projects/{pid}/layouts/{lid}/preview", post(cartography::preview))
        .route("/projects/{pid}/layouts/{lid}/export", post(cartography::export))
        .layer(axum::extract::DefaultBodyLimit::max(48 << 20))
        .layer(RequestBodyLimitLayer::new(48 << 20));

    let mut app = Router::new()
        .nest("/api/v1", uploads.merge(print).merge(api))
        .route("/data-assets/{id}/{version}", get(data::map_assets))
        .route("/data/{*path}", get(data::serve))
        .layer(middleware::from_fn(csrf_guard))
        .layer(middleware::from_fn(metrics::count))
        .with_state(state.clone());

    if let Some(dir) = state.config.web_dir() {
        let index = dir.join("index.html");
        // Compress application assets only. Versioned data objects keep their byte ranges.
        let files = ServeDir::new(&dir).fallback(ServeFile::new(index));
        app = app.fallback_service(CompressionLayer::new().layer(files));
    }
    app
}
