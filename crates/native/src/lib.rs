//! Native services: everything that needs an operating system and therefore must not live in `immersion-core`.
//!
//! * [`boot`] / [`AppState`]: opens the database file, loads the licence (an encrypted file), and builds the command layer
//!   (`immersion-commands::App`) with the native platform implementations (SQLite, reqwest, system clock);
//! * [`dictionary_files`]: conversion of a user-provided legacy SQLite dictionary file;
//! * [`scan_videos`]: the directory walk of the local library;
//! * [`subtitles_local`]: subtitle files next to a local video; [`resync`]: shifting subtitles to the audio (ffmpeg, no network).

pub mod dictionary_files;
pub mod frames;
pub mod resync;
mod scan;
pub mod subtitles_local;

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use immersion_commands::{App, Config, LicenseStorage};
use immersion_core::store::DbError;
use immersion_platform::{Clock, EventSink, HttpClient, NativeStorageBackend, NoopEventSink, ReqwestHttp, SystemClock};
use licensing::LicenseStore;

pub use immersion_commands::App as Commands;
pub use scan::scan_videos;

pub fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("immersion.sqlite3")
}

pub fn license_path(data_dir: &Path) -> PathBuf {
    data_dir.join("license.bin")
}

/// A random id for a fresh installation.
pub fn fresh_install_id() -> String {
    (0..32).map(|_| format!("{:x}", rand::random::<u8>() % 16)).collect()
}

/// The licence in an encrypted file bound to this installation (the native storage; the web build uses the KV store).
struct FileLicenseStorage {
    dir: PathBuf,
    install_id: String,
}

#[async_trait::async_trait]
impl LicenseStorage for FileLicenseStorage {
    async fn load(&self) -> Option<String> {
        LicenseStore::new(license_path(&self.dir), &self.install_id).load().ok().flatten()
    }
    async fn save(&self, token: &str) -> Result<(), String> {
        LicenseStore::new(license_path(&self.dir), &self.install_id).save(token).map_err(|e| e.to_string())
    }
    async fn clear(&self) -> Result<(), String> {
        LicenseStore::new(license_path(&self.dir), &self.install_id).clear().map_err(|e| e.to_string())
    }
}

/// A clock that starts at the given Unix time and then advances with the system's monotonic clock. In production the start
/// is the real time; tests start it at a chosen date (licence expiry, goals…) without waiting.
pub struct OffsetClock {
    start_unix: i64,
    start_ms: u64,
}

impl OffsetClock {
    pub fn starting_at(unix: i64) -> Self {
        Self { start_unix: unix, start_ms: SystemClock.now_millis() }
    }
}

#[async_trait::async_trait]
impl Clock for OffsetClock {
    fn now_unix(&self) -> i64 {
        self.start_unix + ((SystemClock.now_millis() - self.start_ms) / 1000) as i64
    }
    fn now_millis(&self) -> u64 {
        SystemClock.now_millis()
    }
    async fn sleep(&self, millis: u64) {
        SystemClock.sleep(millis).await
    }
}

/// The application: the command layer plus the data folder. Dereferences to [`App`].
pub struct AppState {
    app: App,
    pub data_dir: PathBuf,
}

impl Deref for AppState {
    type Target = App;
    fn deref(&self) -> &App {
        &self.app
    }
}

/// Opens everything from `data_dir` with the native platform implementations. A missing, unreadable or invalid
/// licence just means "no supporter features": the application starts normally.
pub async fn boot(data_dir: &Path, license_public_key: [u8; 32], now_unix_secs: i64) -> Result<AppState, DbError> {
    let mut config = Config::new(license_public_key, fresh_install_id());
    config.env = Arc::new(|k| std::env::var(k).ok());
    // IMMERSION_ANILIST_ENDPOINT / IMMERSION_DICT_MANIFEST_URL: development and end-to-end tests only (local mocks)
    config.anilist_endpoint = std::env::var("IMMERSION_ANILIST_ENDPOINT").ok().filter(|u| !u.is_empty());
    if let Some(u) = std::env::var("IMMERSION_DICT_MANIFEST_URL").ok().filter(|u| !u.is_empty()) {
        config.dict_manifest_url = u;
    }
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
    boot_with(data_dir, config, Arc::new(ReqwestHttp::new()), Arc::new(OffsetClock::starting_at(now_unix_secs)), Arc::new(NoopEventSink)).await
}

/// Same, with an explicit configuration and injected HTTP client, clock and event sink.
pub async fn boot_with(
    data_dir: &Path,
    config: Config,
    http: Arc<dyn HttpClient>,
    clock: Arc<dyn Clock>,
    events: Arc<dyn EventSink>,
) -> Result<AppState, DbError> {
    let db: immersion_core::store::Db = Arc::new(NativeStorageBackend::open(db_path(data_dir))?);
    // the install id is needed to open the licence file: create it first (the command layer reads the same value)
    let install_id = immersion_core::store::install_id(&*db, &config.fresh_install_id).await?;
    let storage = Arc::new(FileLicenseStorage { dir: data_dir.to_path_buf(), install_id });
    let app = App::new(config, db.clone(), db, http, clock, events, storage).await.map_err(immersion_platform::PlatformError::Storage)?;
    Ok(AppState { app, data_dir: data_dir.to_path_buf() })
}
