//! App updates: checked only when the person asks (About → Check for updates), never in the
//! background and never in automated test sessions or with networking forced off.
//!
//! The update manifest (`latest.json`) and installer are signed with the release's updater key
//! (minisign, public key in tauri.conf.json); the plugin verifies the signature before anything
//! runs. A failed or interrupted update leaves the installed version as it was, and every release
//! folder keeps the previous signed installer for going back by hand.

use serde_json::{Value, json};
use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

use crate::workspace::CommandError;

fn blocked() -> Option<&'static str> {
    if std::env::var_os("SOLVOR_TEST_SESSION").is_some() {
        return Some("updates are not checked in automated test sessions");
    }
    if std::env::var_os("SOLVOR_FORCE_OFFLINE").is_some() {
        return Some("networking is turned off for this session");
    }
    None
}

fn err(code: &'static str, e: impl std::fmt::Display) -> CommandError {
    CommandError { code, message: e.to_string() }
}

fn updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, CommandError> {
    let mut b = app.updater_builder();
    // A managed install (or a test) can point at its own update feed.
    if let Ok(url) = std::env::var("SOLVOR_UPDATE_URL") {
        let u = url.parse().map_err(|e| err("invalid_input", format!("SOLVOR_UPDATE_URL: {e}")))?;
        b = b.endpoints(vec![u]).map_err(|e| err("invalid_input", e))?;
    }
    b.build().map_err(|e| err("internal", e))
}

/// Is a newer signed version available? `{current, available: {version, notes, date} | null}`.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Value, CommandError> {
    if let Some(why) = blocked() {
        return Err(err("offline_coverage", why));
    }
    let current = app.package_info().version.to_string();
    let found = updater(&app)?
        .check()
        .await
        .map_err(|e| err("upstream_unavailable", format!("could not check for updates: {e}")))?;
    Ok(json!({
        "current": current,
        "available": found.map(|u| json!({"version": u.version, "notes": u.body, "date": u.date.map(|d| d.to_string())})),
    }))
}

/// Download, verify and install the available update, then restart into it.
#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<(), CommandError> {
    if let Some(why) = blocked() {
        return Err(err("offline_coverage", why));
    }
    // On Linux the app replaces itself only when it runs as an AppImage (APPIMAGE is set by the
    // AppImage runtime). A .deb install belongs to the package manager.
    #[cfg(target_os = "linux")]
    if std::env::var_os("APPIMAGE").is_none() {
        return Err(err(
            "invalid_input",
            "this copy was installed from the .deb package, so it is not updated from inside the app. \
             Download the new .deb from https://gis.solvor.co.in/download/ and install it with \
             `sudo apt install ./<file>.deb`; your projects are kept",
        ));
    }
    let Some(u) = updater(&app)?
        .check()
        .await
        .map_err(|e| err("upstream_unavailable", format!("could not check for updates: {e}")))?
    else {
        return Err(err("not_found", "no update is available"));
    };
    u.download_and_install(|_, _| {}, || {}).await.map_err(|e| {
        err(
            "upstream_unavailable",
            format!("the update did not install; the current version is unchanged ({e})"),
        )
    })?;
    app.restart();
}
