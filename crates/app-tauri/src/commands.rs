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

// ---------- hash sources (explicit user action: the user clicked a source) ----------

/// What the user is told when a hash source cannot be opened (French, like the rest of the UI; the technical cause goes to stderr).
fn source_error(err: &immersion_torrent::TorrentError) -> String {
    use immersion_torrent::TorrentError as E;
    match err {
        E::InvalidInfoHash => "Adresse de source invalide.".into(),
        E::MetadataTimeout => "Aucune réponse pour cette source (personne ne la partage en ce moment). Essayez-en une autre.".into(),
        E::InvalidFile(_) | E::EmptyTorrent | E::NotFound => "Cette source ne contient pas le fichier demandé.".into(),
        E::Librqbit(_) => "Cette source n’a pas pu être ouverte.".into(),
    }
}

/// Opens a source that only has an `infoHash` (+ optional `fileIdx` and the addon's `sources`, whose trackers are filtered) with the local streaming engine and answers
/// `{"url": "http://127.0.0.1:<port>/…"}`: the player reads that address directly, no video byte goes through the IPC.
/// Without `fileIdx` the largest file of the source is played. The engine starts on the first call, never before.
#[tauri::command]
pub async fn play_torrent(app: AppHandle, s: State<'_, Shared>, info_hash: String, file_idx: Option<usize>, sources: Option<Vec<String>>) -> Res {
    use immersion_torrent::{magnet_uri_with_sources, TorrentError, TorrentSession};
    let fail = |err: TorrentError| {
        eprintln!("play_torrent: {err}");
        source_error(&err)
    };
    let magnet = magnet_uri_with_sources(&info_hash, &sources.unwrap_or_default()).map_err(fail)?;
    let engine = s
        .torrents
        .get_or_try_init(|| async {
            let dir = app.path().app_cache_dir().map_err(e)?.join("sources");
            std::fs::create_dir_all(&dir).map_err(e)?;
            TorrentSession::new(dir).await.map_err(|x| {
                eprintln!("play_torrent: {x}");
                source_error(&x)
            })
        })
        .await?;
    let hash = engine.add_magnet(&magnet).await.map_err(fail)?;
    let url = engine.get_stream_url(&hash, file_idx).await.map_err(fail)?;
    // One source at a time on the disk: the previous one (if any) is deleted now that this one is ready.
    engine.retain_only(Some(&hash)).await.map_err(fail)?;
    Ok(json!({ "url": url }).to_string())
}

/// The user left the player: stops the source and **deletes what it downloaded**. Nothing to do when the engine never started.
#[tauri::command]
pub async fn stop_torrent(s: State<'_, Shared>) -> Res {
    if let Some(engine) = s.torrents.get() {
        engine.forget_all().await.map_err(|x| {
            eprintln!("stop_torrent: {x}");
            source_error(&x)
        })?;
    }
    Ok("true".into())
}
