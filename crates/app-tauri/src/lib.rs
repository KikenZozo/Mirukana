//! Thin Tauri shell. Rules: every command returns small JSON (never raw bytes), nothing talks to
//! the network at start-up, and local video is served by the asset protocol — not by the IPC.

pub mod commands;

use std::sync::Arc;

use immersion_native::AppState;

/// Licence public key embedded at build time (see `build.rs`).
pub fn license_public_key() -> [u8; 32] {
    let hex = env!("IMMERSION_PUBKEY_HEX");
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0);
    }
    out
}

pub struct Shared {
    pub state: Arc<AppState>,
    /// The local streaming engine. Created by the first `play_torrent` call, i.e. by the user opening a hash source:
    /// nothing is started (no DHT, no socket) before that.
    pub torrents: tokio::sync::OnceCell<immersion_torrent::TorrentSession>,
    /// The libmpv player, if one is open. Started by `mpv_open` (the user pressing play), never before.
    pub mpv: std::sync::Mutex<Option<std::sync::Arc<immersion_mpv::Mpv>>>,
    /// The picture server of the embedded player (decoded frames as JPEG on 127.0.0.1), alive with the player.
    pub frames: std::sync::Mutex<Option<Arc<immersion_native::frames::FrameServer>>>,
}

/// [`immersion_platform::EventSink`] over Tauri's `emit`: the only place `core` events meet Tauri.
pub struct TauriEventSink(pub tauri::AppHandle);

impl immersion_platform::EventSink for TauriEventSink {
    fn emit(&self, event: &str, payload: &serde_json::Value) {
        use tauri::Emitter;
        let _ = self.0.emit(event, payload.clone());
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            use tauri::Manager;
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
            let mut config = immersion_commands::Config::new(license_public_key(), immersion_native::fresh_install_id());
            config.dev_keys = env!("IMMERSION_KEYS_DEV") == "1";
            config.env = Arc::new(|k| std::env::var(k).ok());
            config.anilist_endpoint = std::env::var("IMMERSION_ANILIST_ENDPOINT").ok().filter(|u| !u.is_empty());
            if let Some(u) = std::env::var("IMMERSION_ID_MAP_ENDPOINT").ok().filter(|u| !u.is_empty()) {
                config.id_map_endpoint = u;
            }
            if let Some(u) = std::env::var("IMMERSION_JIMAKU_ENDPOINT").ok().filter(|u| !u.is_empty()) {
                config.jimaku_endpoint = u;
            }
            if let Some(u) = std::env::var("IMMERSION_AJATT_ENDPOINT").ok().filter(|u| !u.is_empty()) {
                config.ajatt_endpoint = u;
            }
            if let Some(u) = std::env::var("IMMERSION_TRANSLATE_ENDPOINT").ok().filter(|u| !u.is_empty()) {
                config.translate_endpoint = u;
            }
            if let Some(u) = std::env::var("IMMERSION_DICT_MANIFEST_URL").ok().filter(|u| !u.is_empty()) {
                config.dict_manifest_url = u;
            }
            let state = tauri::async_runtime::block_on(immersion_native::boot_with(
                &dir,
                config,
                Arc::new(immersion_platform::ReqwestHttp::new()),
                Arc::new(immersion_native::OffsetClock::starting_at(now)),
                Arc::new(TauriEventSink(app.handle().clone())),
            ))?;
            // Folders the user already chose stay readable by the asset protocol.
            for f in tauri::async_runtime::block_on(commands::saved_folders(&state)) {
                let _ = app.asset_protocol_scope().allow_directory(f, true);
            }
            // Sources are only kept while they play: whatever a previous run left behind (crash, forced quit) goes first.
            // Local disk only, no network.
            let _ = immersion_torrent::clear_dir(&app.path().app_cache_dir()?.join("sources"));
            let _ = std::fs::remove_dir_all(app.path().app_cache_dir()?.join("subs"));
            // libmpv shipped with the installer (Windows: next to the executable or in its resources); a system copy is the fallback.
            if let Ok(exe) = std::env::current_exe() {
                if let Some(d) = exe.parent() {
                    immersion_mpv::add_search_dir(d);
                    immersion_mpv::add_search_dir(d.join("resources"));
                    immersion_mpv::add_search_dir(d.join("libmpv"));
                }
            }
            if let Ok(r) = app.path().resource_dir() {
                immersion_mpv::add_search_dir(&r);
                immersion_mpv::add_search_dir(r.join("libmpv"));
                immersion_mpv::add_search_dir(r.join("resources"));
            }
            app.manage(Shared { state: Arc::new(state), torrents: tokio::sync::OnceCell::new(), mpv: std::sync::Mutex::new(None), frames: std::sync::Mutex::new(None) });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::invoke,
            commands::library_choose_folder,
            commands::dictionary_import,
            commands::update_check,
            commands::update_install,
            commands::play_torrent,
            commands::stop_torrent,
            commands::local_subtitles,
            commands::local_subtitle_read,
            commands::subtitle_resync,
            commands::mpv_available,
            commands::mpv_open,
            commands::mpv_control,
            commands::mpv_close,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}
