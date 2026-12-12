//! The Tauri shell's IPC surface. **One generic command, `invoke`, delegates to `immersion-commands`** (routing,
//! serialisation and errors live there, shared with the web build). Only what needs a native dialog or the
//! file system stays here: choosing a library folder, importing a dictionary file, updates.
//!
//! Contract: **every command returns small JSON text** (≤ 1 MiB, enforced by the command layer). No command returns raw
//! bytes (`Vec<u8>`): video is read by the webview through the asset protocol or the addon's own URL.
//! The `ipc_audit` test in `immersion-core` enforces this on this very file.

use std::sync::Arc;

use immersion_native::{dictionary_files, resync, scan_videos, subtitles_local, AppState};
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

// ------------------------------------------------------------------------------------- local subtitles and resynchronisation
//
// Files next to the video the user chose, and the audio of that video: no network. The video path comes from the library or from the
// picker and must be a video file that exists; the subtitle name must be a subtitle file of the same folder.

fn local_video(path: &str) -> Result<std::path::PathBuf, String> {
    let p = std::path::PathBuf::from(path);
    if !immersion_core::library::is_video(path) || !p.is_file() {
        return Err("Ce n’est pas un fichier vidéo local.".into());
    }
    Ok(p)
}

/// `[{ name, lang, format, size }]`: the subtitle files that go with this video, Japanese first.
#[tauri::command]
pub async fn local_subtitles(video: String) -> Res {
    let p = local_video(&video)?;
    serde_json::to_string(&subtitles_local::neighbour_subtitles(&p).map_err(e)?).map_err(e)
}

/// `{ text }`: the decoded text of one neighbouring subtitle file.
#[tauri::command]
pub async fn local_subtitle_read(video: String, name: String) -> Res {
    let p = local_video(&video)?;
    Ok(json!({ "text": subtitles_local::read_local_subtitle(&p, &name)? }).to_string())
}

/// `{ offset, drift, t0, t1, score }` (seconds): how to move the cues of `text` so that they follow the speech of the video's audio.
/// Needs `ffmpeg`; the work runs on a blocking thread and the answer is a few numbers, never audio.
#[tauri::command]
pub async fn subtitle_resync(video: String, text: String, audio_index: Option<u32>) -> Res {
    let p = local_video(&video)?;
    if text.len() > 5 * 1024 * 1024 {
        return Err("Ces sous-titres sont trop volumineux.".into());
    }
    let cues = immersion_core::study::parse_subtitles(&text);
    let result = tauri::async_runtime::spawn_blocking(move || resync::resync_file(&p, audio_index.unwrap_or(0).min(32), &cues)).await.map_err(e)?;
    serde_json::to_string(&result.map_err(e)?).map_err(e)
}

// ---------------------------------------------------------------------------------------------------- libmpv player
//
// mpv plays in its own native window (any container and codec, ASS rendered by libass, every audio and subtitle track). The
// interface keeps the study tools: it receives the playback state and the text of the current subtitle line through the Tauri
// event `mpv`, and drives the player through `mpv_control`. libmpv is loaded at run time: without it, `mpv_available` says so and
// the interface uses the webview's own player.

use immersion_mpv::{Event as MpvEvent, Mpv, Options as MpvOptions};

/// `{ "available": bool, "reason": string|null }`.
#[tauri::command]
pub async fn mpv_available() -> Res {
    if mpv_disabled() {
        return Ok(json!({ "available": false, "reason": "IMMERSION_DISABLE_MPV" }).to_string());
    }
    Ok(match Mpv::available() {
        Ok(()) => json!({ "available": true, "reason": null }),
        Err(x) => json!({ "available": false, "reason": x.to_string() }),
    }
    .to_string())
}

/// `IMMERSION_DISABLE_MPV=1` keeps the webview's own player (used by the end-to-end test of that player, and as an escape hatch).
fn mpv_disabled() -> bool {
    std::env::var("IMMERSION_DISABLE_MPV").map(|v| !v.is_empty() && v != "0").unwrap_or(false)
}

/// What mpv is allowed to open: a file that exists on this machine, or an http(s) address (an addon's direct URL, or the local
/// stream of a source). Everything else (`file:`, `edl:`, `ytdl:`, `lavf:`, devices…) is refused: the string comes from the page.
fn playable_source(source: &str) -> Result<String, String> {
    let p = std::path::Path::new(source);
    if p.is_absolute() {
        return if p.is_file() { Ok(source.to_string()) } else { Err("Ce fichier est introuvable.".into()) };
    }
    match url::Url::parse(source) {
        Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => Ok(u.to_string()),
        _ => Err("Adresse de lecture non prise en charge.".into()),
    }
}

/// `value` of a time-pos event only when it moved enough to matter (mpv reports every frame; the page needs ~4 per second).
struct TimeThrottle(std::sync::Mutex<f64>);
impl TimeThrottle {
    fn pass(&self, value: &Option<String>) -> bool {
        let Some(t) = value.as_deref().and_then(|v| v.parse::<f64>().ok()) else { return true };
        let mut last = self.0.lock().unwrap();
        if t < *last || t - *last >= 0.2 {
            *last = t;
            true
        } else {
            false
        }
    }
}

fn mpv_payload(ev: MpvEvent) -> Value {
    match ev {
        MpvEvent::Property { name, value } => json!({ "event": "property", "name": name, "value": value }),
        MpvEvent::FileLoaded => json!({ "event": "loaded" }),
        MpvEvent::EndFile { eof, error } => json!({ "event": "end", "eof": eof, "error": error }),
        MpvEvent::Shutdown => json!({ "event": "closed" }),
    }
}

/// Opens `source` (a file path or an http(s) address) in a new mpv window, closing the previous one. With `embedded: {width, height}` there
/// is **no window**: the picture is rendered to memory and served to the page as JPEG (`{ ok, frame_url }`), so that the page can draw
/// its clickable subtitles, dictionary and controls over it, for any codec libmpv can decode (HEVC, 10-bit…).
#[tauri::command]
pub async fn mpv_open(app: AppHandle, s: State<'_, Shared>, source: String, title: Option<String>, embedded: Option<Value>) -> Res {
    use tauri::Emitter;
    if mpv_disabled() {
        return Err("Le lecteur mpv est désactivé.".into());
    }
    let source = playable_source(&source)?;
    let old = s.mpv.lock().unwrap().take();
    let old_frames = s.frames.lock().unwrap().take();
    let handle = app.clone();
    let throttle = std::sync::Arc::new(TimeThrottle(std::sync::Mutex::new(-1.0)));
    let size = embedded.as_ref().map(|e| (e["width"].as_u64().unwrap_or(1280).clamp(64, 4096) as u32, e["height"].as_u64().unwrap_or(720).clamp(64, 4096) as u32));
    let opts = MpvOptions { headless: false, embedded: size.is_some(), title: title.map(|t| t.chars().take(200).collect()), ..Default::default() };
    let (mpv, server) = tokio::task::spawn_blocking(move || -> Result<(Arc<Mpv>, Option<Arc<immersion_native::frames::FrameServer>>), String> {
        if let Some(old) = old {
            old.close(); // the previous player is gone before the next one opens
        }
        if let Some(f) = old_frames {
            f.stop();
        }
        let mpv = Mpv::start(&opts, move |ev| {
            if let MpvEvent::Property { name, value } = &ev {
                if name == "time-pos" && !throttle.pass(value) {
                    return;
                }
            }
            let _ = handle.emit("mpv", mpv_payload(ev));
        })
        .map_err(|x| {
            eprintln!("mpv_open: {x}");
            "Le lecteur mpv n’a pas pu démarrer.".to_string()
        })?;
        let mpv = Arc::new(mpv);
        let mut server = None;
        if let Some((w, h)) = size {
            // the server asks the player for the current picture whenever a page connects (a paused video sends none by itself)
            let again = Arc::downgrade(&mpv);
            let srv = Arc::new(immersion_native::frames::FrameServer::start(move || {
                if let Some(m) = again.upgrade() {
                    m.resend();
                }
            }).map_err(|x| {
                eprintln!("mpv_open: frame server: {x}");
                "Le lecteur n’a pas pu démarrer.".to_string()
            })?);
            let push = srv.clone();
            mpv.start_frames(w, h, move |f| push.push(f.width, f.height, f.rgb0)).map_err(|x| {
                eprintln!("mpv_open: frames: {x}");
                "Le rendu de l’image n’est pas pris en charge par cette version de libmpv.".to_string()
            })?;
            server = Some(srv);
        }
        mpv.command(&["loadfile", &source]).map_err(|x| {
            eprintln!("mpv_open: {x}");
            "Cette vidéo n’a pas pu être ouverte.".to_string()
        })?;
        Ok((mpv, server))
    })
    .await
    .map_err(e)??;
    let frame_url = server.as_ref().map(|f| f.url());
    *s.frames.lock().unwrap() = server;
    *s.mpv.lock().unwrap() = Some(mpv);
    Ok(json!({ "ok": true, "frame_url": frame_url }).to_string())
}

fn current_mpv(s: &Shared) -> Result<std::sync::Arc<Mpv>, String> {
    s.mpv.lock().unwrap().clone().ok_or_else(|| "Aucune lecture en cours.".to_string())
}

fn number(args: &Value, key: &str) -> Result<f64, String> {
    args[key].as_f64().filter(|n| n.is_finite()).ok_or_else(|| format!("argument `{key}` manquant"))
}

/// Drives the open player. Every action is explicit and its arguments are checked here: the page never sends mpv a free-form command.
///
/// `pause {value}`, `seek {seconds, absolute}`, `speed {value}` (0.25–4), `ab_loop {a, b}` (seconds, null to clear),
/// `track {kind: "sid"|"secondary-sid"|"aid", id}` (null = none), `subtitle_add {url, format, title}`, `subtitle_visible {value}`.
#[tauri::command]
pub async fn mpv_control(app: AppHandle, s: State<'_, Shared>, action: String, args: Option<Value>) -> Res {
    let args = args.unwrap_or(Value::Null);
    let mpv = current_mpv(&s)?;
    let bad = |x: immersion_mpv::MpvError| {
        eprintln!("mpv_control {action}: {x}");
        "Le lecteur n’a pas accepté cette commande.".to_string()
    };
    let set = |name: &str, v: &str| mpv.set(name, v).map_err(bad);
    match action.as_str() {
        "pause" => set("pause", if args["value"].as_bool().ok_or("argument `value` manquant")? { "yes" } else { "no" })?,
        "seek" => {
            let secs = number(&args, "seconds")?;
            let mode = if args["absolute"].as_bool().unwrap_or(false) { "absolute+exact" } else { "relative+exact" };
            mpv.command(&["seek", &secs.to_string(), mode]).map_err(bad)?;
        }
        "speed" => {
            let v = number(&args, "value")?;
            if !(0.25..=4.0).contains(&v) {
                return Err("Vitesse hors limites (0,25 à 4).".into());
            }
            set("speed", &v.to_string())?;
        }
        "ab_loop" => {
            for (key, prop) in [("a", "ab-loop-a"), ("b", "ab-loop-b")] {
                match args[key].as_f64() {
                    Some(t) if t.is_finite() && t >= 0.0 => set(prop, &t.to_string())?,
                    _ => set(prop, "no")?,
                }
            }
        }
        "track" => {
            let prop = match args["kind"].as_str() {
                Some(k @ ("sid" | "secondary-sid" | "aid")) => k,
                _ => return Err("Type de piste inconnu.".into()),
            };
            match args["id"].as_u64() {
                Some(id) => set(prop, &id.to_string())?,
                None => set(prop, "no")?,
            }
        }
        // positive = the subtitles come later (mpv's `sub-delay`)
        "subtitle_delay" => {
            let secs = number(&args, "seconds")?;
            if !(-600.0..=600.0).contains(&secs) {
                return Err("Décalage hors limites (±600 s).".into());
            }
            set("sub-delay", &secs.to_string())?;
        }
        // the page's picture area changed (embedded player): render at that size
        "resize" => {
            let (w, h) = (number(&args, "width")?, number(&args, "height")?);
            if !(64.0..=4096.0).contains(&w) || !(64.0..=4096.0).contains(&h) {
                return Err("Taille d’image hors limites.".into());
            }
            mpv.resize(w as u32, h as u32);
        }
        "volume" => {
            let v = number(&args, "value")?;
            if !(0.0..=130.0).contains(&v) {
                return Err("Volume hors limites (0 à 130).".into());
            }
            set("volume", &v.to_string())?;
        }
        "subtitle_visible" => set("sub-visibility", if args["value"].as_bool().unwrap_or(true) { "yes" } else { "no" })?,
        "subtitle_add" => {
            let format = args["format"].as_str().filter(|f| matches!(*f, "srt" | "ass" | "ssa" | "vtt")).ok_or("format de sous-titres non pris en charge")?;
            let title: String = args["title"].as_str().unwrap_or("sous-titres").chars().filter(|c| !c.is_control()).take(80).collect();
            // either the text of a file the user picked, or an address fetched through the command layer (same download rules,
            // the Jimaku key only goes to Jimaku); either way mpv reads a file written in the cache
            let text = match (args["text"].as_str(), args["url"].as_str()) {
                (Some(t), _) if t.len() <= 2 * 1024 * 1024 => t.to_string(),
                (Some(_), _) => return Err("Ce fichier de sous-titres est trop volumineux.".into()),
                (None, Some(url)) => {
                    let reply = s.state.invoke("subtitle_text", &json!({ "url": url }).to_string()).await?;
                    serde_json::from_str::<Value>(&reply).map_err(e)?["text"].as_str().unwrap_or_default().to_string()
                }
                (None, None) => return Err("argument `url` ou `text` manquant".into()),
            };
            let dir = app.path().app_cache_dir().map_err(e)?.join("subs");
            std::fs::create_dir_all(&dir).map_err(e)?;
            let n = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
            let file = dir.join(format!("{n:04}.{format}"));
            std::fs::write(&file, text).map_err(e)?;
            mpv.command(&["sub-add", &file.to_string_lossy(), "select", &title, "ja"]).map_err(bad)?;
        }
        "secondary_visible" => set("secondary-sub-visibility", if args["value"].as_bool().unwrap_or(true) { "yes" } else { "no" })?,
        // text drawn by mpv over the video (the machine translation of the current line); null removes it
        "overlay" => {
            let data = match args["text"].as_str().filter(|t| !t.trim().is_empty()) {
                Some(t) => ass_overlay(t),
                None => String::new(),
            };
            mpv.command(&["osd-overlay", "1", "ass-events", &data]).map_err(bad)?;
        }
        _ => return Err(format!("action inconnue `{action}`")),
    }
    Ok("true".into())
}

/// One ASS event for `osd-overlay`: small, translucent box at the top centre, the text escaped so it can never be read as ASS markup.
fn ass_overlay(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control() || *c == '\n').take(300).collect();
    // `\` and the braces are ASS syntax; a line break is `\N`
    let escaped = clean.replace('\\', "\\\\").replace('{', "\\{").replace('}', "\\}").replace('\n', "\\N");
    format!("{{\\an8\\fs22\\bord2\\shad0\\1c&HFFFFFF&\\3c&H000000&\\3a&H60&\\alpha&H20&}}{escaped}")
}

/// Closes the player (and removes the subtitle files written for it). Nothing to do when none is open.
#[tauri::command]
pub async fn mpv_close(app: AppHandle, s: State<'_, Shared>) -> Res {
    let old = s.mpv.lock().unwrap().take();
    if let Some(f) = s.frames.lock().unwrap().take() {
        f.stop();
    }
    if let Some(old) = old {
        let _ = tokio::task::spawn_blocking(move || old.close()).await;
    }
    if let Ok(dir) = app.path().app_cache_dir() {
        let _ = std::fs::remove_dir_all(dir.join("subs"));
    }
    Ok("true".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpv_only_opens_files_that_exist_or_http_addresses() {
        assert!(playable_source("http://127.0.0.1:4000/torrents/ab/stream/1").is_ok());
        assert!(playable_source("https://cdn.example/a.mkv").is_ok());
        for bad in ["file:///etc/passwd", "edl://a", "ytdl://x", "lavf://x", "smb://x/y", "relative/path.mkv", "", "http://", "tv://", "/definitely/not/here.mkv"] {
            assert!(playable_source(bad).is_err(), "{bad}");
        }
        let f = std::env::temp_dir().join(format!("mpv-source-{}.mkv", std::process::id()));
        std::fs::write(&f, b"x").unwrap();
        assert!(playable_source(f.to_str().unwrap()).is_ok());
        let _ = std::fs::remove_file(f);
    }

    #[test]
    fn overlay_text_can_never_become_ass_markup() {
        let o = ass_overlay("Il {\\an1\\fs200}a dit\nbonjour \\N");
        let body = o.split_once('}').unwrap().1;
        assert!(!body.contains("{\\an1"), "{o}");
        assert!(body.contains("\\{") && body.contains("\\}") && body.contains("\\N"));
        assert_eq!(ass_overlay("a\u{7}b").split_once('}').unwrap().1, "ab", "control characters are dropped");
    }

    #[test]
    fn mpv_time_updates_are_thinned_but_seeks_pass() {
        let t = TimeThrottle(std::sync::Mutex::new(-1.0));
        let v = |x: &str| Some(x.to_string());
        assert!(t.pass(&v("1.0")));
        assert!(!t.pass(&v("1.05")) && !t.pass(&v("1.15")));
        assert!(t.pass(&v("1.25")));
        assert!(t.pass(&v("0.5")), "a seek backwards always passes");
        assert!(t.pass(&None), "no value (nothing playing) always passes");
    }
}
