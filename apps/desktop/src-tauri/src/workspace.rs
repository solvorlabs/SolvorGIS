//! Local adapter for the shared workspace: project store, engine operations and the public
//! data set, exposed as typed Tauri commands. Blocking work runs off the main thread.

use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::Serialize;
use serde_json::{Value, json};
use solvor_gis_engine::{
    dataset::{DataSet, Resolved, VerifyReport},
    elevation,
    query::{self, FeatureQuery},
};
use solvor_project_store::local::{LocalProjectStore, ProjectError};
use tauri::http;

pub struct LocalWorkspace {
    pub store: LocalProjectStore,
    pub dataset: Option<Arc<DataSet>>,
    pub dataset_error: Option<String>,
    pub verify: Option<VerifyReport>,
}

/// Error shape mirrored by the TypeScript transport (`code` drives ConflictError etc.).
#[derive(Debug, Serialize)]
pub struct CommandError {
    pub code: &'static str,
    pub message: String,
}

impl From<ProjectError> for CommandError {
    fn from(e: ProjectError) -> Self {
        let code = match e {
            ProjectError::Conflict { .. } => "conflict",
            ProjectError::NotFound(_) => "not_found",
            ProjectError::Invalid(_) => "invalid_input",
            _ => "internal",
        };
        Self { code, message: e.to_string() }
    }
}

impl From<anyhow::Error> for CommandError {
    fn from(e: anyhow::Error) -> Self {
        Self { code: "invalid_input", message: format!("{e:#}") }
    }
}

type Res<T> = Result<T, CommandError>;

fn internal(e: impl std::fmt::Display) -> CommandError {
    CommandError { code: "internal", message: e.to_string() }
}

/// Locate the data set: packaged resources, `SOLVOR_DATASET_DIR`, or the dev build.
pub fn find_dataset(resource_dir: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("SOLVOR_DATASET_DIR") {
        return Some(PathBuf::from(d));
    }
    if let Some(res) = resource_dir {
        let base = res.join("data");
        if let Ok(entries) = std::fs::read_dir(&base) {
            for e in entries.flatten() {
                if let Ok(vs) = std::fs::read_dir(e.path()) {
                    for v in vs.flatten() {
                        if v.path().join("catalog.json").exists() {
                            return Some(v.path());
                        }
                    }
                }
            }
        }
    }
    // Development: walk up from the executable / cwd to the repository root.
    let starts = [std::env::current_exe().ok(), std::env::current_dir().ok()];
    for start in starts.into_iter().flatten() {
        for dir in start.ancestors() {
            if let Some(p) = solvor_gis_engine::dataset::dev_dataset_root(dir, "solvor-delft") {
                return Some(p);
            }
        }
    }
    None
}

pub fn open(workspace_dir: PathBuf, dataset_dir: Option<PathBuf>) -> Res<LocalWorkspace> {
    let store = LocalProjectStore::open(workspace_dir)?;
    let (dataset, verify, dataset_error) = match dataset_dir {
        Some(d) => match DataSet::open(&d, true) {
            Ok((ds, rep)) => (Some(Arc::new(ds)), Some(rep), None),
            Err(e) => (None, None, Some(format!("{e:#}"))),
        },
        None => (None, None, Some("no public data set is installed".into())),
    };
    Ok(LocalWorkspace { store, dataset, dataset_error, verify })
}

fn dataset(ws: &LocalWorkspace) -> Res<Arc<DataSet>> {
    ws.dataset.clone().ok_or_else(|| CommandError {
        code: "offline_coverage",
        message: ws.dataset_error.clone().unwrap_or_else(|| "no data set".into()),
    })
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(internal)?
}

type W<'a> = tauri::State<'a, Arc<LocalWorkspace>>;

#[tauri::command]
pub async fn catalog(ws: W<'_>) -> Res<Value> {
    Ok(dataset(&ws)?.catalog.clone())
}

#[tauri::command]
pub async fn list_projects(ws: W<'_>) -> Res<Value> {
    let ws = ws.inner().clone();
    blocking(move || serde_json::to_value(ws.store.list()?).map_err(internal)).await
}

#[tauri::command]
pub async fn create_project(ws: W<'_>, document: Value) -> Res<Value> {
    let ws = ws.inner().clone();
    blocking(move || serde_json::to_value(ws.store.create(document)?).map_err(internal)).await
}

#[tauri::command]
pub async fn open_project(ws: W<'_>, id: String) -> Res<Value> {
    let ws = ws.inner().clone();
    blocking(move || serde_json::to_value(ws.store.load(&id)?).map_err(internal)).await
}

#[tauri::command]
pub async fn save_project(ws: W<'_>, id: String, document: Value, base_revision: i64) -> Res<i64> {
    let ws = ws.inner().clone();
    blocking(move || Ok(ws.store.save(&id, &document, base_revision)?)).await
}

#[tauri::command]
pub async fn delete_project(ws: W<'_>, id: String) -> Res<()> {
    let ws = ws.inner().clone();
    blocking(move || Ok(ws.store.delete(&id)?)).await
}

#[tauri::command]
pub async fn query_features(ws: W<'_>, query: Value) -> Res<Value> {
    let errors = solvor_contracts::validate("feature-query.schema.json", &query);
    if !errors.is_empty() {
        return Err(CommandError { code: "invalid_input", message: errors.join("; ") });
    }
    let q: FeatureQuery = serde_json::from_value(query).map_err(internal)?;
    let ds = dataset(&ws)?;
    blocking(move || match ds.resolve(&q.dataset_logical_id)? {
        Resolved::Features { gpkg, layer } => {
            Ok(serde_json::to_value(query::query(&gpkg, &layer, &q)?).map_err(internal)?)
        }
        _ => Err(CommandError { code: "invalid_input", message: "dataset has no feature store".into() }),
    })
    .await
}

#[tauri::command]
pub async fn get_features(ws: W<'_>, dataset_logical_id: String, ids: Vec<i64>) -> Res<Value> {
    let ds = dataset(&ws)?;
    blocking(move || match ds.resolve(&dataset_logical_id)? {
        Resolved::Features { gpkg, layer } => Ok(json!(query::features(&gpkg, &layer, &ids)?)),
        _ => Err(CommandError { code: "invalid_input", message: "dataset has no feature store".into() }),
    })
    .await
}

#[tauri::command]
pub async fn sample_elevation(ws: W<'_>, points: Vec<[f64; 2]>) -> Res<Value> {
    let ds = dataset(&ws)?;
    blocking(move || {
        let dem = ds.elevation_raster().ok_or_else(|| CommandError {
            code: "offline_coverage",
            message: "no elevation data installed".into(),
        })?;
        Ok(json!(elevation::sample(&dem, &points)?))
    })
    .await
}

/// Save a ready-to-publish snapshot (committed revision + data set reference) for publishing
/// from the hosted app when online.
#[tauri::command]
pub async fn save_snapshot(ws: W<'_>, id: String) -> Res<String> {
    let ws = ws.inner().clone();
    blocking(move || {
        let p = ws.store.load(&id)?;
        let dir = ws.store.layout().root.join("snapshots");
        std::fs::create_dir_all(&dir).map_err(internal)?;
        let file = dir.join(format!("{id}-r{}.json", p.revision));
        let snap = json!({"kind": "solvor-publish-snapshot", "version": 1, "revision": p.revision,
            "savedAt": chrono_now(), "document": p.document});
        std::fs::write(&file, serde_json::to_vec_pretty(&snap).map_err(internal)?).map_err(internal)?;
        Ok(file.to_string_lossy().to_string())
    })
    .await
}

fn chrono_now() -> String {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    format!("{}", d.as_secs())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `solvor://localhost/data/<path>`: catalog-listed data files with Range support.
pub fn serve_data(ws: &LocalWorkspace, rel: &str, range: Option<&str>) -> http::Response<Vec<u8>> {
    let rel = percent_decode(rel);
    let Some(ds) = &ws.dataset else { return crate::text(404, "no data set installed") };
    let Some((path, len, sha)) = ds.file(&rel) else { return crate::text(404, "not in catalog") };
    read_range(&path, len, sha, range)
}

pub fn read_range(path: &Path, len: u64, sha: &str, range: Option<&str>) -> http::Response<Vec<u8>> {
    const MAX: u64 = 16 << 20;
    let parsed = range.and_then(|h| {
        let spec = h.trim().strip_prefix("bytes=")?;
        let (s, e) = spec.split_once('-')?;
        let start: u64 = s.parse().ok()?;
        let end = if e.is_empty() {
            len.saturating_sub(1)
        } else {
            e.parse::<u64>().ok()?.min(len.saturating_sub(1))
        };
        Some((start, end))
    });
    let (status, start, end) = match parsed {
        Some((s, e)) if s < len && s <= e => (206u16, s, e.min(s + MAX - 1)),
        Some(_) => {
            return crate::cors(http::Response::builder().status(416))
                .header("Content-Range", format!("bytes */{len}"))
                .body(Vec::new())
                .unwrap();
        }
        None => (200, 0, len.saturating_sub(1)),
    };
    let mut buf = vec![0u8; (end + 1 - start) as usize];
    let read = std::fs::File::open(path).and_then(|mut f| {
        f.seek(SeekFrom::Start(start))?;
        f.read_exact(&mut buf)
    });
    if read.is_err() {
        return crate::text(500, "read failed");
    }
    let ct = match path.extension().and_then(|e| e.to_str()) {
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("pbf") => "application/x-protobuf",
        _ => "application/octet-stream",
    };
    let mut b = crate::cors(http::Response::builder().status(status))
        .header("Content-Type", ct)
        .header("Accept-Ranges", "bytes")
        .header("ETag", format!("\"{}\"", &sha[..20.min(sha.len())]));
    if status == 206 {
        b = b.header("Content-Range", format!("bytes {start}-{end}/{len}"));
    }
    b.body(buf).unwrap()
}
