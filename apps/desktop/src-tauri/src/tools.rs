//! Tool packs on the desktop: install a signed `.sgistool` from local media (Offline → Tools),
//! list what is installed, and use a verified installed routing worker in place of the bundled
//! one. See `solvor_workspace_data::toolpack`.

use std::path::PathBuf;

use serde_json::{Value, json};
use solvor_workspace_data::{location::routing, toolpack};

use crate::userdata::UserData;
use crate::workspace::CommandError;

type U<'a> = tauri::State<'a, std::sync::Arc<UserData>>;

pub fn tools_root(ud: &UserData) -> PathBuf {
    ud.root.join("tools")
}

/// At start-up: prefer a verified installed routing worker (a damaged one is ignored).
pub fn use_installed(ud: &UserData) {
    let t = toolpack::installed(&tools_root(ud), "routing-worker");
    if let Some(t) = &t {
        eprintln!("routing worker from tool pack {} ({})", t.version, t.entry.display());
    }
    routing::use_installed_worker(t.map(|t| t.entry));
}

fn err(e: anyhow::Error) -> CommandError {
    CommandError { code: "invalid_input", message: format!("{e:#}") }
}

#[tauri::command]
pub async fn tools_list(ud: U<'_>) -> Result<Value, CommandError> {
    let ud = ud.inner().clone();
    Ok(json!({"tools": toolpack::list(&tools_root(&ud)), "platform": toolpack::platform()}))
}

/// Install a tool pack from an earlier raw upload (or a path), after verifying it.
#[tauri::command]
pub async fn tools_install(
    ud: U<'_>,
    path: Option<String>,
    upload_id: Option<String>,
) -> Result<Value, CommandError> {
    let ud = ud.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let file = match (path, upload_id) {
            (Some(p), _) => PathBuf::from(p),
            (None, Some(u)) => std::fs::read_dir(ud.uploads().join(&u))
                .map_err(|e| err(e.into()))?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.is_file())
                .ok_or_else(|| err(anyhow::anyhow!("upload is empty")))?,
            _ => return Err(err(anyhow::anyhow!("choose a tool pack file (.sgistool)"))),
        };
        let t = toolpack::install(&file, &tools_root(&ud)).map_err(err)?;
        if t.id == "routing-worker" {
            routing::use_installed_worker(Some(t.entry.clone()));
        }
        Ok(json!({"tool": t}))
    })
    .await
    .map_err(|e| CommandError { code: "internal", message: e.to_string() })?
}
