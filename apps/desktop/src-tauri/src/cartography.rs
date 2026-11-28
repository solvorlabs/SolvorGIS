//! Desktop cartography adapter: field summaries, chart aggregates, and print-layout preview and
//! export against the project on this device. Same scene, labels and validation as the hosted
//! API; exports land in the export folder (`SOLVOR_EXPORT_DIR` or Downloads/Solvor GIS exports).

use std::{path::PathBuf, sync::Arc};

use serde_json::Value;
use solvor_workspace_data::cartography::{self, ChartRequest, ExportRequest, LayoutJob, SummaryRequest};
use tauri::AppHandle;

use crate::{
    userdata::{export_dir, run},
    workspace::{CommandError, LocalWorkspace},
};

type Res<T> = Result<T, CommandError>;
type W<'a> = tauri::State<'a, Arc<LocalWorkspace>>;

/// Write a generated text file (style document, legend SVG, problem report) to the export folder.
#[tauri::command]
pub async fn save_export_file(app: AppHandle, name: String, text: String, dir: Option<String>) -> Res<Value> {
    let target = dir.map(PathBuf::from).unwrap_or_else(|| export_dir(&app));
    run(move || {
        let safe: String = name
            .chars()
            .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' })
            .collect();
        let safe = safe.trim_matches(|c| c == '.' || c == '-').to_string();
        if safe.is_empty() || !(safe.ends_with(".json") || safe.ends_with(".svg") || safe.ends_with(".txt")) {
            anyhow::bail!("only .json, .svg and .txt files can be saved here");
        }
        std::fs::create_dir_all(&target)?;
        let path = target.join(&safe);
        let tmp = target.join(format!(".{safe}.part"));
        std::fs::write(&tmp, text.as_bytes())?;
        std::fs::rename(&tmp, &path)?;
        Ok(serde_json::json!({"path": path, "bytes": text.len()}))
    })
    .await
}

#[tauri::command]
pub async fn carto_summary(ws: W<'_>, project_id: String, request: SummaryRequest) -> Res<Value> {
    let ws = ws.inner().clone();
    run(move || {
        let st = ws.ud.store(&project_id)?;
        let ds = ws.active_dataset();
        Ok(serde_json::to_value(cartography::summary_for(&st, ds.as_deref(), &request)?)?)
    })
    .await
}

#[tauri::command]
pub async fn carto_aggregate(ws: W<'_>, project_id: String, request: ChartRequest) -> Res<Value> {
    let ws = ws.inner().clone();
    run(move || {
        let st = ws.ud.store(&project_id)?;
        let ds = ws.active_dataset();
        Ok(serde_json::to_value(cartography::aggregate_for(&st, ds.as_deref(), &request)?)?)
    })
    .await
}

/// The document to render: the caller's (unsaved edits) or the saved one, migrated.
fn document(ws: &LocalWorkspace, project_id: &str, document: Option<Value>) -> anyhow::Result<(Value, i64)> {
    let saved = ws.store.load(project_id)?;
    let (doc, rev) = match document {
        Some(d) if d.is_object() => (d, saved.revision),
        _ => (saved.document, saved.revision),
    };
    let (doc, _) = solvor_project_store::migrate::migrate_document(doc)?;
    if doc["id"].as_str() != Some(project_id) {
        anyhow::bail!("document id does not match project id");
    }
    Ok((doc, rev))
}

fn work_dir(ws: &LocalWorkspace) -> PathBuf {
    ws.ud.root.join("scratch").join("print").join(solvor_workspace_data::model::new_id())
}

#[tauri::command]
pub async fn layout_preview(
    ws: W<'_>,
    project_id: String,
    layout_id: String,
    dpi: Option<f64>,
    document: Option<Value>,
    basemap: Option<cartography::BasemapImage>,
) -> Res<Value> {
    let ws = ws.inner().clone();
    run(move || {
        let (doc, revision) = self::document(&ws, &project_id, document)?;
        let st = ws.ud.store(&project_id)?;
        let ds = ws.active_dataset();
        let work = work_dir(&ws);
        std::fs::create_dir_all(&work)?;
        let job = LayoutJob {
            basemap: basemap.as_ref(),
            doc: &doc,
            revision,
            layout_id: &layout_id,
            dataset: ds.as_deref(),
            store: &st,
            blobs: &ws.ud.blobs,
            work: &work,
        };
        let r = cartography::layout_preview(&job, dpi.unwrap_or(48.0));
        let _ = std::fs::remove_dir_all(&work);
        r
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn layout_export(
    app: AppHandle,
    ws: W<'_>,
    project_id: String,
    layout_id: String,
    request: ExportRequest,
    document: Option<Value>,
    dir: Option<String>,
    basemap: Option<cartography::BasemapImage>,
) -> Res<Value> {
    let target = dir.map(PathBuf::from).unwrap_or_else(|| export_dir(&app));
    let ws = ws.inner().clone();
    run(move || {
        let (doc, revision) = self::document(&ws, &project_id, document)?;
        let st = ws.ud.store(&project_id)?;
        let ds = ws.active_dataset();
        let work = work_dir(&ws);
        std::fs::create_dir_all(&work)?;
        std::fs::create_dir_all(&target)?;
        let job = LayoutJob {
            basemap: basemap.as_ref(),
            doc: &doc,
            revision,
            layout_id: &layout_id,
            dataset: ds.as_deref(),
            store: &st,
            blobs: &ws.ud.blobs,
            work: &work,
        };
        let r = cartography::layout_export(&job, &request, &target);
        let _ = std::fs::remove_dir_all(&work);
        Ok(serde_json::to_value(r?)?)
    })
    .await
}
