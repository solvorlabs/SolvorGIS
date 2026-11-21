//! Desktop adapter for Phase 6: place search, reverse lookup, coordinates, routes and stop
//! optimization against the data set on this device (the bundled one or the project's offline
//! package). Same service and answers as the hosted API.

use std::sync::{Arc, OnceLock};

use serde::Deserialize;
use serde_json::Value;
use solvor_workspace_data::location::{
    LocationError, LocationService, ServiceCache, coords,
    routing::{Mode, Objective, OptimizeRequest, RouteRequest},
    search::{ReverseQuery, SearchQuery},
};

use crate::workspace::{CommandError, LocalWorkspace};

type Res<T> = Result<T, CommandError>;
type W<'a> = tauri::State<'a, Arc<LocalWorkspace>>;

fn cache() -> &'static ServiceCache {
    static C: OnceLock<ServiceCache> = OnceLock::new();
    C.get_or_init(ServiceCache::default)
}

fn code(e: &LocationError) -> &'static str {
    match e.code {
        "no_road_nearby" => "invalid_input",
        "missing_resource" => "offline_coverage",
        c => c,
    }
}

fn lerr(e: LocationError) -> CommandError {
    CommandError { code: code(&e), message: e.full_message() }
}

fn service(ws: &LocalWorkspace) -> Res<Arc<LocationService>> {
    let ds = ws.active_dataset().ok_or_else(|| CommandError {
        code: "offline_coverage",
        message: "no public data set is installed on this device".into(),
    })?;
    let key = format!("{}|{}", ds.root.display(), ds.version());
    Ok(cache().get(&key, || LocationService::from_catalog(&ds.catalog, &|rel| ds.file(rel).map(|f| f.0))))
}

async fn run<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| CommandError { code: "internal", message: e.to_string() })?
}

fn val<T: serde::Serialize>(v: T) -> Res<Value> {
    serde_json::to_value(v).map_err(|e| CommandError { code: "internal", message: e.to_string() })
}

#[tauri::command]
pub async fn location_info(ws: W<'_>) -> Res<Value> {
    let ws = ws.inner().clone();
    run(move || Ok(service(&ws)?.info())).await
}

#[tauri::command]
pub async fn location_search(ws: W<'_>, body: SearchQuery) -> Res<Value> {
    let ws = ws.inner().clone();
    run(move || val(service(&ws)?.search(&body).map_err(lerr)?)).await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReverseBody {
    #[serde(flatten)]
    pub query: ReverseQuery,
    /// "route" re-ranks the nearest candidates by route.
    #[serde(default)]
    pub by: Option<String>,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub objective: Objective,
}

#[tauri::command]
pub async fn location_reverse(ws: W<'_>, body: ReverseBody) -> Res<Value> {
    let ws = ws.inner().clone();
    run(move || {
        let by = (body.by.as_deref() == Some("route")).then_some((body.mode, body.objective));
        val(service(&ws)?.reverse(&body.query, by).map_err(lerr)?)
    })
    .await
}

#[tauri::command]
pub async fn location_coordinates(body: coords::CoordRequest) -> Res<Value> {
    run(move || val(coords::parse(&body).map_err(lerr)?)).await
}

#[tauri::command]
pub async fn routing_route(ws: W<'_>, body: RouteRequest) -> Res<Value> {
    let ws = ws.inner().clone();
    run(move || {
        let s = service(&ws)?;
        val(s.router().map_err(lerr)?.route(&body).map_err(lerr)?)
    })
    .await
}

#[tauri::command]
pub async fn routing_optimize(ws: W<'_>, body: OptimizeRequest) -> Res<Value> {
    let ws = ws.inner().clone();
    run(move || {
        let s = service(&ws)?;
        val(s.router().map_err(lerr)?.optimize(&body).map_err(lerr)?)
    })
    .await
}
