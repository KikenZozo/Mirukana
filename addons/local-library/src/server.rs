//! HTTP server: the five protocol endpoints plus `/media`, `/subs` and `/poster`. Files are only ever served BY ID from the scanned
//! index (a client can never ask for an arbitrary path), `Range` is supported by `ServeFile`, the `Host` header is checked
//! (anti DNS-rebinding) and CORS is restricted to the origins listed in the configuration.

use std::path::PathBuf;
use std::sync::Arc;

use addon_protocol::{Manifest, Meta, MetaPreview, Stream, Subtitle};
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use serde_json::json;
use tower::ServiceExt;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::ServeFile;

use crate::config::Config;
use crate::scan::{Item, Library};

pub const ADDON_ID: &str = "com.immersion.local";

pub struct AppState {
    pub library: Library,
    pub base_url: String,
    pub cache_dir: PathBuf,
    pub ffmpeg: bool,
    pub hosts: Vec<String>,
}

pub fn ffmpeg_available() -> bool {
    std::process::Command::new("ffmpeg").arg("-version").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

pub fn manifest() -> Manifest {
    Manifest::parse(
        &json!({
            "id": ADDON_ID,
            "version": "0.1.0",
            "name": "Ma bibliothèque (local)",
            "description": "Sert les vidéos de VOTRE dossier personnel, sur cette machine uniquement.",
            "types": ["movie", "anime"],
            "catalogs": [{ "type": "movie", "id": "local", "name": "Ma bibliothèque" }],
            "resources": ["catalog", "meta", "stream", "subtitles"],
            "idPrefixes": ["local:", "anilist:"]
        })
        .to_string(),
    )
    .expect("the manifest is valid")
}

fn strip_json(s: &str) -> &str {
    s.strip_suffix(".json").unwrap_or(s)
}

pub fn build_state(cfg: &Config, library: Library, port: u16) -> AppState {
    let mut hosts = cfg.allowed_hosts.clone();
    if hosts.is_empty() {
        hosts = vec![format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}")];
    }
    AppState {
        base_url: format!("http://127.0.0.1:{port}"),
        cache_dir: cfg.cache_dir.clone().unwrap_or_else(|| std::env::temp_dir().join("immersion-local-library")),
        ffmpeg: ffmpeg_available(),
        library,
        hosts,
    }
}

impl AppState {
    fn poster_url(&self, it: &Item) -> Option<String> {
        self.ffmpeg.then(|| format!("{}/poster/{}.jpg", self.base_url, short(&it.id)))
    }
    fn preview(&self, it: &Item) -> MetaPreview {
        MetaPreview { id: it.id.clone(), kind: "movie".into(), name: it.title.clone(), poster: self.poster_url(it), year: it.year }
    }
}

fn short(id: &str) -> &str {
    id.strip_prefix("local:").unwrap_or(id)
}

pub fn router(state: AppState, allowed_origins: &[String]) -> Router {
    let origins: Vec<HeaderValue> = allowed_origins.iter().filter_map(|o| HeaderValue::from_str(o).ok()).collect();
    let state = Arc::new(state);
    Router::new()
        .route("/manifest.json", get(|| async { Json(manifest()) }))
        .route("/catalog/{kind}/{id}", get(catalog))
        .route("/meta/{kind}/{id}", get(meta))
        .route("/stream/{kind}/{id}", get(streams))
        .route("/subtitles/{kind}/{id}", get(subtitles))
        .route("/media/{id}", get(media))
        .route("/subs/{id}/{n}", get(sub_file))
        .route("/poster/{file}", get(poster))
        .layer(middleware::from_fn_with_state(state.clone(), check_host))
        .layer(CorsLayer::new().allow_origin(AllowOrigin::list(origins)).allow_methods([axum::http::Method::GET]).allow_headers([header::RANGE]))
        .with_state(state)
}

/// Refuses requests whose `Host` is not one of ours: a hostile web page cannot reach the library through a DNS-rebinding trick.
async fn check_host(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("").to_lowercase();
    if st.hosts.iter().any(|h| h.to_lowercase() == host) {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, Json(json!({ "error": "host not allowed" }))).into_response()
    }
}

async fn catalog(State(st): State<Arc<AppState>>, Path((_kind, id)): Path<(String, String)>) -> Json<serde_json::Value> {
    let metas: Vec<MetaPreview> = if strip_json(&id) == "local" { st.library.items.iter().map(|i| st.preview(i)).collect() } else { Vec::new() };
    Json(json!({ "metas": metas }))
}

async fn meta(State(st): State<Arc<AppState>>, Path((_kind, id)): Path<(String, String)>) -> Response {
    match st.library.get(strip_json(&id)) {
        Some(it) => {
            let m = Meta {
                id: it.id.clone(),
                kind: "movie".into(),
                name: it.title.clone(),
                description: format!("Fichier local : {}", it.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
                poster: st.poster_url(it),
                background: None,
                genres: vec![],
                year: it.year,
            };
            Json(json!({ "meta": m })).into_response()
        }
        None => (StatusCode::NOT_FOUND, Json(json!({ "error": "unknown id" }))).into_response(),
    }
}

fn items_for<'a>(st: &'a AppState, id: &str) -> Vec<&'a Item> {
    if let Some(n) = id.strip_prefix("anilist:").and_then(|n| n.parse::<i64>().ok()) {
        st.library.by_anilist(n)
    } else {
        st.library.get(id).into_iter().collect()
    }
}

async fn streams(State(st): State<Arc<AppState>>, Path((_kind, id)): Path<(String, String)>) -> Json<serde_json::Value> {
    let streams: Vec<Stream> = items_for(&st, strip_json(&id))
        .into_iter()
        .map(|it| Stream {
            name: Some("Bibliothèque locale".into()),
            title: it.path.file_name().map(|n| n.to_string_lossy().to_string()),
            url: Some(format!("{}/media/{}", st.base_url, short(&it.id))),
            size: Some(it.size),
            ..Default::default()
        })
        .collect();
    Json(json!({ "streams": streams }))
}

async fn subtitles(State(st): State<Arc<AppState>>, Path((_kind, id)): Path<(String, String)>) -> Json<serde_json::Value> {
    let subs: Vec<Subtitle> = items_for(&st, strip_json(&id))
        .into_iter()
        .flat_map(|it| {
            it.subs.iter().enumerate().map(|(n, s)| Subtitle { id: format!("{}-{n}", short(&it.id)), url: format!("{}/subs/{}/{n}", st.base_url, short(&it.id)), lang: s.lang.clone(), addon_id: None })
        })
        .collect();
    Json(json!({ "subtitles": subs }))
}

/// The video file itself, by id. `ServeFile` handles `Range` (206 / `Content-Range`), `If-Range`, conditional requests and the MIME type.
async fn media(State(st): State<Arc<AppState>>, Path(id): Path<String>, req: Request) -> Response {
    match st.library.get(&id) {
        Some(it) => ServeFile::new(&it.path).oneshot(req).await.map(|r| r.into_response()).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn sub_file(State(st): State<Arc<AppState>>, Path((id, n)): Path<(String, usize)>, req: Request) -> Response {
    match st.library.get(&id).and_then(|it| it.subs.get(n)) {
        Some(s) => ServeFile::new(&s.path).oneshot(req).await.map(|r| r.into_response()).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Poster = one frame of the video, extracted on first request with `ffmpeg` (if installed) and cached.
async fn poster(State(st): State<Arc<AppState>>, Path(file): Path<String>, req: Request) -> Response {
    let id = file.strip_suffix(".jpg").unwrap_or(&file).to_string();
    let Some(it) = st.library.get(&id) else { return StatusCode::NOT_FOUND.into_response() };
    if !st.ffmpeg {
        return StatusCode::NOT_FOUND.into_response();
    }
    let out = st.cache_dir.join(format!("{}.jpg", short(&it.id)));
    if !out.exists() {
        if tokio::fs::create_dir_all(&st.cache_dir).await.is_err() {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        for ss in ["5", "0"] {
            let ok = tokio::process::Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error", "-ss", ss, "-i"])
                .arg(&it.path)
                .args(["-frames:v", "1", "-vf", "scale=300:-2"])
                .arg(&out)
                .stdin(std::process::Stdio::null())
                .status()
                .await
                .map(|s| s.success())
                .unwrap_or(false);
            if ok && out.exists() {
                break;
            }
        }
    }
    if out.exists() {
        ServeFile::new(out).oneshot(req).await.map(|r| r.into_response()).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}
