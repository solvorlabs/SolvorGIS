//! Desktop Earth-observation adapter: the same imagery, pixel value, time, weather and georeferencing
//! operations as the hosted API, against the project's own GeoPackage and blob store.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use solvor_workspace_data::{
    analysis::raster::georef, eo, model::TimeInfo, store::FeatureStore, time, weather,
};

use crate::{userdata::UserData, workspace::CommandError};

type Res<T> = Result<T, CommandError>;
type U<'a> = tauri::State<'a, Arc<UserData>>;

fn err(e: anyhow::Error) -> CommandError {
    let m = format!("{e:#}");
    let code = if m.contains("working offline") || m.contains("could not connect") {
        "upstream_unavailable"
    } else {
        "invalid_input"
    };
    CommandError { code, message: m }
}

async fn run<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| CommandError { code: "internal", message: e.to_string() })?
        .map_err(err)
}

#[tauri::command]
pub async fn eo_value(ud: U<'_>, project_id: String, id: String, lon: f64, lat: f64) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || eo::sample(&ud.store(&project_id)?.get(&id)?, &ud.blobs, lon, lat)).await
}

#[tauri::command]
pub async fn eo_set_time(ud: U<'_>, project_id: String, id: String, time: Option<TimeInfo>) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || Ok(serde_json::to_value(eo::set_time(&ud.store(&project_id)?, &id, time)?)?)).await
}

#[tauri::command]
pub async fn eo_materialize(ud: U<'_>, project_id: String, body: eo::MaterializeRequest) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let p = ud.policy()?;
        let rec = eo::materialize(&ud.store(&project_id)?, &ud.blobs, &body, &p)?;
        Ok(json!({"dataset": rec}))
    })
    .await
}

#[tauri::command]
pub async fn eo_elevation(ud: U<'_>, project_id: String, body: eo::DemRequest) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let p = ud.policy()?;
        let rec = eo::elevation_for_area(&ud.store(&project_id)?, &ud.blobs, &body, &p)?;
        Ok(json!({"dataset": rec}))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineBody {
    pub dataset_id: String,
    #[serde(default)]
    pub bbox: Option<[f64; 4]>,
    #[serde(default)]
    pub datetime: Option<String>,
    #[serde(default)]
    pub max_cloud: Option<f64>,
}

#[tauri::command]
pub async fn eo_offline(ud: U<'_>, project_id: String, body: OfflineBody) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        eo::offline_search(
            &ud.store(&project_id)?,
            &body.dataset_id,
            body.bbox,
            body.datetime.as_deref(),
            body.max_cloud,
        )
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhcnBody {
    /// A file on this device …
    #[serde(default)]
    pub path: Option<String>,
    /// … or one sent with `ud_upload`.
    #[serde(default)]
    pub upload_id: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub station: weather::Station,
    #[serde(default)]
    pub name: Option<String>,
}

#[tauri::command]
pub async fn eo_ghcn(ud: U<'_>, project_id: String, body: GhcnBody) -> Res<Value> {
    let ud = ud.inner().clone();
    run(move || {
        let path = match (&body.path, &body.upload_id, &body.file) {
            (Some(p), _, _) => std::path::PathBuf::from(p),
            (None, Some(u), Some(f))
                if u.chars().all(|c| c.is_ascii_alphanumeric()) && !f.contains(['/', '\\']) =>
            {
                ud.uploads().join(u).join(f)
            }
            _ => anyhow::bail!("choose a GHCN-Daily file"),
        };
        let bytes = std::fs::read(&path)?;
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let (rec, summary) =
            weather::import_ghcn(&ud.store(&project_id)?, &bytes, &body.station, body.name, &name)?;
        Ok(json!({"dataset": rec, "summary": summary}))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FitBody {
    pub gcps: Vec<georef::Gcp>,
    #[serde(default)]
    pub order: Option<u8>,
    pub gcp_crs: String,
}

#[tauri::command]
pub async fn georef_fit(body: FitBody) -> Res<Value> {
    match georef::fit(&body.gcps, body.order, &body.gcp_crs) {
        Ok(f) => Ok(serde_json::to_value(f).unwrap_or(Value::Null)),
        Err(e) => Err(CommandError {
            code: if e.code == "ill_conditioned" { "ill_conditioned" } else { "invalid_input" },
            message: e.message,
        }),
    }
}

#[tauri::command]
pub async fn time_frames(start: String, end: String, step: time::Step) -> Res<Value> {
    time::frames(&start, &end, step, 5000).map(|f| json!({"frames": f})).map_err(err)
}

/// Weather snapshots for `svc_add` (`ncei`, `openmeteo`).
pub fn weather_snapshot(
    st: &dyn FeatureStore,
    body: &Value,
    p: &solvor_workspace_data::net::NetPolicy,
) -> anyhow::Result<Value> {
    let kind = body["kind"].as_str().unwrap_or("");
    let url = body["url"].as_str().ok_or_else(|| anyhow::anyhow!("url missing"))?;
    let q: weather::WeatherQuery = serde_json::from_value(body["query"].clone()).unwrap_or_default();
    Ok(json!({"dataset": weather::snapshot(st, kind, url, q, body["name"].as_str().map(str::to_string), p)?}))
}

// ------------------------------------------------------------------ Elevation

type W<'a> = tauri::State<'a, Arc<crate::workspace::LocalWorkspace>>;

fn elevation_sources(
    ws: &crate::workspace::LocalWorkspace,
    project_id: &str,
) -> anyhow::Result<Vec<solvor_workspace_data::terrain::ElevationSource>> {
    use solvor_workspace_data::terrain;
    let mut out = match ws.active_dataset() {
        Some(ds) if ws.dataset.as_ref().is_some_and(|bundled| Arc::ptr_eq(bundled, &ds)) => ws
            .bundled_elevation
            .get_or_init(|| terrain::public_sources(&ds.catalog, &|rel| ds.file(rel).map(|f| f.0)))
            .clone(),
        Some(ds) => terrain::public_sources(&ds.catalog, &|rel| ds.file(rel).map(|f| f.0)),
        None => vec![],
    };
    if !project_id.is_empty() {
        let st = ws.ud.store(project_id)?;
        out.extend(terrain::user_sources(&st.list()?, &ws.ud.blobs));
    }
    Ok(out)
}

#[tauri::command]
pub async fn terrain_sources(ws: W<'_>, project_id: String) -> Res<Value> {
    let ws = ws.inner().clone();
    run(move || Ok(json!({"sources": elevation_sources(&ws, &project_id)?}))).await
}

#[tauri::command]
pub async fn terrain_profile(
    ws: W<'_>,
    project_id: String,
    body: solvor_workspace_data::terrain::ProfileRequest,
) -> Res<Value> {
    let ws = ws.inner().clone();
    run(move || {
        let src = elevation_sources(&ws, &project_id)?
            .into_iter()
            .find(|s| s.id == body.source)
            .ok_or_else(|| anyhow::anyhow!("unknown elevation source {}", body.source))?;
        solvor_workspace_data::terrain::profile(&src, &body)
    })
    .await
}

/// `terrain/<project>/<source>/<z>/<x>/<y>.png` (Terrain-RGB from the DEM on this device).
pub fn serve_terrain(ws: &crate::workspace::LocalWorkspace, rest: &str) -> tauri::http::Response<Vec<u8>> {
    let respond = |status: u16, ct: &str, body: Vec<u8>| {
        crate::cors(tauri::http::Response::builder().status(status))
            .header("Content-Type", ct)
            .body(body)
            .unwrap()
    };
    let parts: Vec<&str> = rest.split('/').collect();
    let [pid, source, z, x, y] = parts.as_slice() else {
        return respond(404, "text/plain", b"bad terrain path".to_vec());
    };
    let source = crate::workspace::percent_decode(source);
    let (Ok(z), Ok(x), Ok(y)) =
        (z.parse::<u8>(), x.parse::<u32>(), y.trim_end_matches(".png").parse::<u32>())
    else {
        return respond(400, "text/plain", b"bad tile".to_vec());
    };
    let pid = if *pid == "-" { "" } else { pid };
    match elevation_sources(ws, pid).and_then(|s| {
        let src = s
            .into_iter()
            .find(|e| e.id == source)
            .ok_or_else(|| anyhow::anyhow!("unknown elevation source"))?;
        solvor_workspace_data::terrain::terrain_tile(&src.path, src.vertical_units, z, x, y)
    }) {
        Ok(Some(png)) => respond(200, "image/png", png),
        Ok(None) => respond(204, "image/png", vec![]),
        Err(e) => respond(400, "text/plain", format!("{e:#}").into_bytes()),
    }
}
