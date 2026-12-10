//! The Tauri shell's IPC surface. **One generic command, `invoke`, delegates to `immersion-commands`** (routing,
//! serialisation and errors live there, shared with the web build). Only what needs a native dialog or the
//! file system stays here: choosing a library folder, importing a dictionary file, updates.
//!
//! Contract: **every command returns small JSON text** (≤ 1 MiB, enforced by the command layer). No command returns raw
//! bytes (`Vec<u8>`): video is read by the webview through the asset protocol or the addon's own URL.
//! The `ipc_audit` test in `immersion-core` enforces this on this very file.

use immersion_native::{dictionary_files, scan_videos, AppState};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::Shared;

type Res = Result<String, String>;

fn e<T: std::fmt::Display>(x: T) -> String {
    x.to_string()
}

const FOLDERS_KEY: &str = "library_folders";

pub async fn saved_folders(state: &AppState) -> Vec<String> {
    state.db.get_setting(FOLDERS_KEY).await.ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Every platform-independent command (`app_status`, `addons_list`, `flashcard_add`, …): see `immersion-commands`.
#[tauri::command]
pub async fn invoke(s: State<'_, Shared>, command: String, payload: String) -> Res {
    s.state.invoke(&command, &payload).await
}

/// Lets the user pick a folder, grants the asset protocol read access to it, lists its videos and matches them against AniList.
#[tauri::command]
pub async fn library_choose_folder(app: AppHandle, s: State<'_, Shared>) -> Res {
    let picked = app.dialog().file().blocking_pick_folder();
    let Some(path) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok("null".into());
    };
    app.asset_protocol_scope().allow_directory(&path, true).map_err(e)?;
    let mut folders = saved_folders(&s.state).await;
    let p = path.to_string_lossy().to_string();
    if !folders.contains(&p) {
        folders.push(p);
    }
    s.state.db.put_setting(FOLDERS_KEY, &serde_json::to_string(&folders).map_err(e)?).await.map_err(e)?;
    let files = scan_videos(&path);
    let report = s.state.library.scan_and_match(s.state.active_profile().await, &files, &s.state.catalog).await.map_err(e)?;
    serde_json::to_string(&report).map_err(e)
}

/// Imports a user-provided dictionary database in the legacy SQLite layout (nothing is bundled).
#[tauri::command]
pub async fn dictionary_import(app: AppHandle, s: State<'_, Shared>) -> Res {
    let Some(src) = app.dialog().file().blocking_pick_file().and_then(|p| p.into_path().ok()) else {
        return Ok("null".into());
    };
    let _ = &app;
    dictionary_files::import_file(&src, &*s.state.db).await?;
    Ok("true".into())
}

// ---------- updates (explicit user action only: nothing is checked at launch) ----------

/// Asks the release feed whether a newer *signed* version exists.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Res {
    use tauri_plugin_updater::UpdaterExt;
    let current = app.package_info().version.to_string();
    let update = app.updater().map_err(e)?.check().await.map_err(e)?;
    let v: Value = json!({ "current": current, "available": update.as_ref().map(|u| json!({ "version": u.version, "notes": u.body })) });
    Ok(v.to_string())
}

/// Downloads, verifies the Ed25519 signature, installs. On any failure the installed version is untouched.
#[tauri::command]
pub async fn update_install(app: AppHandle) -> Res {
    use tauri_plugin_updater::UpdaterExt;
    let Some(update) = app.updater().map_err(e)?.check().await.map_err(e)? else {
        return Ok(json!({ "installed": false }).to_string());
    };
    update.download_and_install(|_, _| {}, || {}).await.map_err(e)?;
    Ok(json!({ "installed": true, "version": update.version, "restart_needed": true }).to_string())
}
