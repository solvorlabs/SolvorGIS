//! Operational metrics for alerting (Prometheus text format).
//!
//! `GET /api/v1/metrics` with `Authorization: Bearer $SOLVOR_METRICS_TOKEN`; without that
//! variable the route answers 404, so a deployment exposes metrics only to its monitoring.
//! Nothing here records who made a request, what they searched or where: only counts.
//!
//! - `solvor_http_responses_total{class}`: responses by status class (API error rate);
//! - `solvor_api_errors_total{code}`: typed errors by code;
//! - `solvor_upstream_throttled_total`: upstream services that refused or throttled a request;
//! - `solvor_download_errors_total`: failed package/file downloads and URL imports;
//! - `solvor_jobs_queued`, `solvor_jobs_oldest_queued_seconds`: queue depth and age;
//! - `solvor_jobs_stale_leases`: running jobs whose lease has expired (a lost worker);
//! - `solvor_storage_bytes`, `solvor_database_bytes`: storage growth.

use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::{Shared, error::ApiError};

static RESPONSES: [AtomicU64; 5] =
    [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
static UPSTREAM_THROTTLED: AtomicU64 = AtomicU64::new(0);
static DOWNLOAD_ERRORS: AtomicU64 = AtomicU64::new(0);
static ERRORS: Mutex<BTreeMap<&'static str, u64>> = Mutex::new(BTreeMap::new());
static STORAGE: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

/// Called for every typed API error (from `ApiError::into_response`).
pub fn record_error(code: &'static str, message: &str) {
    *ERRORS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(code).or_insert(0) += 1;
    let m = message.to_ascii_lowercase();
    if code == "rate_limited"
        || code == "upstream_unavailable"
        || m.contains("http 429")
        || m.contains("http 503")
        || m.contains("too many requests")
        || m.contains("throttl")
    {
        UPSTREAM_THROTTLED.fetch_add(1, Ordering::Relaxed);
    }
}

/// Middleware: count responses by status class, and failed downloads.
pub async fn count(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let res = next.run(req).await;
    let s = res.status().as_u16();
    let class = (s / 100).clamp(1, 5) as usize - 1;
    RESPONSES[class].fetch_add(1, Ordering::Relaxed);
    let download = path.contains("/packages/") || path.ends_with("/import-url") || path.starts_with("/data/");
    if download && s >= 400 && s != 404 && s != 401 && s != 403 {
        DOWNLOAD_ERRORS.fetch_add(1, Ordering::Relaxed);
    }
    res
}

fn dir_bytes(p: &std::path::Path) -> u64 {
    let mut n = 0;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(_) => n += e.metadata().map(|m| m.len()).unwrap_or(0),
                Err(_) => {}
            }
        }
    }
    n
}

/// Size of the object store, measured at most once a minute (walking it is not free).
fn storage_bytes(state: &Shared) -> u64 {
    let mut g = STORAGE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((t, n)) = *g
        && t.elapsed() < Duration::from_secs(60)
    {
        return n;
    }
    let n = state.config.files_root().map(|p| dir_bytes(&p)).unwrap_or(0);
    *g = Some((Instant::now(), n));
    n
}

pub async fn metrics(State(state): State<Shared>, headers: HeaderMap) -> Result<Response, ApiError> {
    let Ok(token) = std::env::var("SOLVOR_METRICS_TOKEN") else {
        return Err(ApiError::not_found());
    };
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if token.is_empty() || given != Some(token.as_str()) {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "permission_denied",
            "metrics need the monitoring token",
        ));
    }
    let (queued, oldest): (i64, Option<f64>) = sqlx::query_as(
        "SELECT count(*), EXTRACT(EPOCH FROM (clock_timestamp() - min(created_at)))::float8 FROM jobs WHERE state = 'queued'",
    )
    .fetch_one(&state.db)
    .await?;
    let (stale,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM jobs WHERE state IN ('running', 'cancel_requested') AND lease_expires < clock_timestamp()")
            .fetch_one(&state.db)
            .await?;
    let (db_bytes,): (i64,) =
        sqlx::query_as("SELECT pg_database_size(current_database())").fetch_one(&state.db).await?;
    let st = state.clone();
    let storage = tokio::task::spawn_blocking(move || storage_bytes(&st)).await.unwrap_or(0);

    let mut out = String::new();
    let mut metric = |name: &str, kind: &str, help: &str, lines: Vec<(String, f64)>| {
        out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}\n"));
        for (labels, v) in lines {
            out.push_str(&format!("{name}{labels} {v}\n"));
        }
    };
    let classes = ["1xx", "2xx", "3xx", "4xx", "5xx"];
    metric(
        "solvor_http_responses_total",
        "counter",
        "HTTP responses by status class.",
        classes
            .iter()
            .enumerate()
            .map(|(i, c)| (format!("{{class=\"{c}\"}}"), RESPONSES[i].load(Ordering::Relaxed) as f64))
            .collect(),
    );
    let errors = ERRORS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    metric(
        "solvor_api_errors_total",
        "counter",
        "Typed API errors by code.",
        errors.iter().map(|(c, n)| (format!("{{code=\"{c}\"}}"), *n as f64)).collect(),
    );
    metric(
        "solvor_upstream_throttled_total",
        "counter",
        "Upstream services that refused or throttled a request.",
        vec![(String::new(), UPSTREAM_THROTTLED.load(Ordering::Relaxed) as f64)],
    );
    metric(
        "solvor_download_errors_total",
        "counter",
        "Failed package and file downloads and URL imports.",
        vec![(String::new(), DOWNLOAD_ERRORS.load(Ordering::Relaxed) as f64)],
    );
    metric("solvor_jobs_queued", "gauge", "Jobs waiting to run.", vec![(String::new(), queued as f64)]);
    metric(
        "solvor_jobs_oldest_queued_seconds",
        "gauge",
        "Age of the oldest queued job.",
        vec![(String::new(), oldest.unwrap_or(0.0))],
    );
    metric(
        "solvor_jobs_stale_leases",
        "gauge",
        "Running jobs whose lease expired (lost worker).",
        vec![(String::new(), stale as f64)],
    );
    metric(
        "solvor_storage_bytes",
        "gauge",
        "Bytes in the object store.",
        vec![(String::new(), storage as f64)],
    );
    metric(
        "solvor_database_bytes",
        "gauge",
        "Size of the project database.",
        vec![(String::new(), db_bytes as f64)],
    );
    Ok(([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], out).into_response())
}
