//! The boundary between the portable logic (`immersion-core`, `addon-protocol`) and the world.
//!
//! Nothing here touches the operating system. Native implementations live in `immersion-native`
//! (SQLite, reqwest, system clock); web implementations (OPFS, `fetch`, `Date.now()`) are iteration-6 work.
//!
//! All I/O traits are `async` (every web implementation is asynchronous) and object-safe (`Arc<dyn …>`).
//! On `wasm32` the futures are not `Send`; [`SendSync`] and the `async_trait` attributes adapt accordingly.

pub use serde_json::Value as Json;

use thiserror::Error;

/// `Send + Sync` on native targets, nothing on `wasm32` (JS objects are neither).
#[cfg(not(target_arch = "wasm32"))]
pub trait SendSync: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + ?Sized> SendSync for T {}
#[cfg(target_arch = "wasm32")]
pub trait SendSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> SendSync for T {}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum PlatformError {
    #[error("timeout")]
    Timeout,
    #[error("network error: {0}")]
    Network(String),
    #[error("response too large (limit {0} bytes)")]
    TooLarge(u64),
    #[error("storage error: {0}")]
    Storage(String),
    #[error("not implemented on this platform: {0}")]
    Unsupported(String),
}

// ------------------------------------------------------------------ Clock
/// Time source and timer (injectable for tests; `Date.now()` / `setTimeout` on the web).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait Clock: SendSync {
    /// Wall clock, Unix seconds.
    fn now_unix(&self) -> i64;
    /// Monotonic milliseconds from an arbitrary origin (back-off, deadlines).
    fn now_millis(&self) -> u64;
    async fn sleep(&self, millis: u64);
}

/// A clock that never moves and whose `sleep` never returns: for tests of pure logic.
#[derive(Debug, Clone, Copy)]
pub struct FixedClock(pub i64);

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Clock for FixedClock {
    fn now_unix(&self) -> i64 {
        self.0
    }
    fn now_millis(&self) -> u64 {
        (self.0 as u64).saturating_mul(1000)
    }
    async fn sleep(&self, _millis: u64) {
        std::future::pending::<()>().await
    }
}

// ------------------------------------------------------------------ HTTP
#[derive(Debug, Clone, Default)]
pub struct HttpOptions {
    pub timeout_ms: Option<u64>,
    pub headers: Vec<(String, String)>,
    /// Fails with [`PlatformError::TooLarge`] past this size.
    pub max_bytes: Option<u64>,
}

impl HttpOptions {
    pub fn timeout(mut self, ms: u64) -> Self {
        self.timeout_ms = Some(ms);
        self
    }
    pub fn max_bytes(mut self, n: u64) -> Self {
        self.max_bytes = Some(n);
        self
    }
    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_string(), v.to_string()));
        self
    }
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Outgoing HTTP (addons, AniList, dictionary). A non-2xx status is returned, not an error.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait HttpClient: SendSync {
    async fn get(&self, url: &str, opts: &HttpOptions) -> Result<HttpResponse, PlatformError>;
    async fn post(&self, url: &str, body: &[u8], opts: &HttpOptions) -> Result<HttpResponse, PlatformError>;
}

// ------------------------------------------------------------------ Storage
/// Persistence: **collections of JSON documents** addressed by string keys (no SQL).
///
/// * `put`/`get`/`delete` address one document; `list(collection, prefix)` returns the documents whose key starts
///   with `prefix`, ordered by key (that is the only "query": keys are composed as `{scope}:{id}` so that a prefix
///   selects a profile, a series, …); `put_many` is atomic; `next_id` is a per-collection counter.
/// * Native: one SQLite table `kv(collection, key, value)`. Web: an in-memory store persisted by a JS adapter
///   (OPFS / IndexedDB), see `immersion-web`.
/// * Settings are a view over the `settings` collection (`get_setting`/`put_setting`/`delete_setting`).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait StorageBackend: SendSync {
    async fn get(&self, collection: &str, key: &str) -> Result<Option<Json>, PlatformError>;
    async fn put(&self, collection: &str, key: &str, value: &Json) -> Result<(), PlatformError>;
    /// All-or-nothing.
    async fn put_many(&self, collection: &str, items: &[(String, Json)]) -> Result<(), PlatformError>;
    /// Returns whether a document existed.
    async fn delete(&self, collection: &str, key: &str) -> Result<bool, PlatformError>;
    /// Deletes every document whose key starts with `prefix`; returns how many.
    async fn delete_prefix(&self, collection: &str, prefix: &str) -> Result<u64, PlatformError>;
    /// Documents whose key starts with `prefix` (empty prefix = the whole collection), ordered by key.
    async fn list(&self, collection: &str, prefix: &str) -> Result<Vec<(String, Json)>, PlatformError>;
    /// Next value of the collection's counter (1, 2, 3, …).
    async fn next_id(&self, collection: &str) -> Result<i64, PlatformError>;

    async fn get_setting(&self, key: &str) -> Result<Option<String>, PlatformError> {
        Ok(self.get("settings", key).await?.and_then(|v| v.as_str().map(String::from)))
    }
    async fn put_setting(&self, key: &str, value: &str) -> Result<(), PlatformError> {
        self.put("settings", key, &Json::String(value.to_string())).await
    }
    async fn delete_setting(&self, key: &str) -> Result<(), PlatformError> {
        self.delete("settings", key).await.map(|_| ())
    }
}

/// Zero-padded id for keys that must sort numerically.
pub fn id_key(id: i64) -> String {
    format!("{id:012}")
}

// ------------------------------------------------------------------ Events
/// Pushes events to the UI (Tauri `emit` natively, a JS callback on the web). Synchronous and object-safe: fire-and-forget.
pub trait EventSink: SendSync {
    fn emit(&self, event: &str, payload: &Json);
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopEventSink;
impl EventSink for NoopEventSink {
    fn emit(&self, _event: &str, _payload: &Json) {}
}

#[cfg(feature = "native")]
mod native;
#[cfg(feature = "native")]
pub use native::{NativeStorageBackend, ReqwestHttp, SystemClock};

#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
mod wasm;
#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
pub use wasm::{WasmClock, WasmEventSink, WasmHttpClient, WasmStorageBackend};
