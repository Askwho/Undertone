//! Updates from GitHub Releases. Undertone looks for a new version quietly (the window
//! asks at launch and every few hours, unless that is turned off) and installs one only
//! when asked: it downloads the installer, saves your place, puts the games' volumes back
//! and then hands over to the installer, which starts the new version when it is done.

use crate::{err, save_place, save_window_place, App, R};
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::UpdaterExt;

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current: String,
    pub notes: Option<String>,
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> R<Option<UpdateInfo>> {
    let found = app.updater().map_err(err)?.check().await.map_err(err)?;
    if let Some(u) = &found {
        log::info!("update available: {} (running {})", u.version, u.current_version);
    }
    Ok(found.map(|u| UpdateInfo { version: u.version.clone(), current: u.current_version.clone(), notes: u.body.clone() }))
}

#[tauri::command]
pub async fn install_update(app: AppHandle) -> R<()> {
    let update = app
        .updater()
        .map_err(err)?
        .check()
        .await
        .map_err(err)?
        .ok_or_else(|| "Undertone is already up to date.".to_string())?;
    log::info!("downloading update {}", update.version);
    let mut got = 0usize;
    let h = app.clone();
    let bytes = update
        .download(
            move |chunk, total| {
                got += chunk;
                let _ = h.emit_to("main", "update-progress", serde_json::json!({ "got": got, "total": total }));
            },
            || {},
        )
        .await
        .map_err(err)?;
    log::info!("installing update {}", update.version);
    save_window_place(&app);
    save_place(&app);
    app.state::<Arc<App>>().mix.shutdown();
    // On Windows this starts the installer and exits; the installer starts the new version.
    if let Err(e) = update.install(bytes) {
        log::error!("update failed to install: {e}");
        // The mixer has been stopped, so start again cleanly rather than limp on.
        app.restart();
    }
    Ok(())
}
