//! Native implementations of the platform traits.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rusqlite::Connection;

use crate::{Clock, HttpClient, HttpOptions, HttpResponse, Json, PlatformError, StorageBackend};

fn storage_err(e: rusqlite::Error) -> PlatformError {
    PlatformError::Storage(e.to_string())
}

/// SQLite through `rusqlite` (bundled), used as a document store: one table `kv(collection, key, value)`.
/// The only place the application touches `rusqlite`.
pub struct NativeStorageBackend {
    conn: Mutex<Connection>,
}

const KV_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS kv (collection TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (collection, key)) WITHOUT ROWID;";

impl NativeStorageBackend {
    fn wrap(conn: Connection) -> Result<Self, PlatformError> {
        conn.execute_batch(KV_SCHEMA).map_err(storage_err)?;
        Ok(Self { conn: Mutex::new(conn) })
    }
    pub fn open(path: impl AsRef<Path>) -> Result<Self, PlatformError> {
        if let Some(dir) = path.as_ref().parent() {
            std::fs::create_dir_all(dir).map_err(|e| PlatformError::Storage(e.to_string()))?;
        }
        Self::wrap(Connection::open(path).map_err(storage_err)?)
    }
    pub fn open_in_memory() -> Result<Self, PlatformError> {
        Self::wrap(Connection::open_in_memory().map_err(storage_err)?)
    }
    /// Raw access for one-off migrations of legacy files (e.g. a user-provided SQLite dictionary).
    pub fn with_connection<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, PlatformError> {
        f(&self.conn()).map_err(storage_err)
    }
    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().expect("database lock")
    }
}

fn json(text: String) -> Result<Json, PlatformError> {
    serde_json::from_str(&text).map_err(|e| PlatformError::Storage(format!("corrupted document: {e}")))
}

fn upper_bound(prefix: &str) -> String {
    format!("{prefix}\u{10FFFF}")
}

#[async_trait::async_trait]
impl StorageBackend for NativeStorageBackend {
    async fn get(&self, collection: &str, key: &str) -> Result<Option<Json>, PlatformError> {
        let c = self.conn();
        let mut st = c.prepare_cached("SELECT value FROM kv WHERE collection = ?1 AND key = ?2").map_err(storage_err)?;
        let mut rows = st.query([collection, key]).map_err(storage_err)?;
        match rows.next().map_err(storage_err)? {
            Some(r) => Ok(Some(json(r.get::<_, String>(0).map_err(storage_err)?)?)),
            None => Ok(None),
        }
    }
    async fn put(&self, collection: &str, key: &str, value: &Json) -> Result<(), PlatformError> {
        self.conn()
            .prepare_cached("INSERT INTO kv (collection, key, value) VALUES (?1, ?2, ?3) ON CONFLICT(collection, key) DO UPDATE SET value = excluded.value")
            .and_then(|mut st| st.execute([collection, key, &value.to_string()]))
            .map(|_| ())
            .map_err(storage_err)
    }
    async fn put_many(&self, collection: &str, items: &[(String, Json)]) -> Result<(), PlatformError> {
        let mut c = self.conn();
        let tx = c.transaction().map_err(storage_err)?;
        {
            let mut st = tx.prepare("INSERT INTO kv (collection, key, value) VALUES (?1, ?2, ?3) ON CONFLICT(collection, key) DO UPDATE SET value = excluded.value").map_err(storage_err)?;
            for (k, v) in items {
                st.execute([collection, k.as_str(), &v.to_string()]).map_err(storage_err)?;
            }
        }
        tx.commit().map_err(storage_err)
    }
    async fn delete(&self, collection: &str, key: &str) -> Result<bool, PlatformError> {
        self.conn().execute("DELETE FROM kv WHERE collection = ?1 AND key = ?2", [collection, key]).map(|n| n > 0).map_err(storage_err)
    }
    async fn delete_prefix(&self, collection: &str, prefix: &str) -> Result<u64, PlatformError> {
        self.conn()
            .execute("DELETE FROM kv WHERE collection = ?1 AND key >= ?2 AND key < ?3", [collection, prefix, &upper_bound(prefix)])
            .map(|n| n as u64)
            .map_err(storage_err)
    }
    async fn list(&self, collection: &str, prefix: &str) -> Result<Vec<(String, Json)>, PlatformError> {
        let c = self.conn();
        let mut st = c.prepare_cached("SELECT key, value FROM kv WHERE collection = ?1 AND key >= ?2 AND key < ?3 ORDER BY key").map_err(storage_err)?;
        let rows = st.query_map([collection, prefix, &upper_bound(prefix)], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(storage_err)?;
        let mut out = Vec::new();
        for r in rows {
            let (k, v) = r.map_err(storage_err)?;
            out.push((k, json(v)?));
        }
        Ok(out)
    }
    async fn next_id(&self, collection: &str) -> Result<i64, PlatformError> {
        let mut c = self.conn();
        let tx = c.transaction().map_err(storage_err)?;
        let cur: i64 = tx
            .query_row("SELECT value FROM kv WHERE collection = '_counters' AND key = ?1", [collection], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let next = cur + 1;
        tx.execute("INSERT INTO kv (collection, key, value) VALUES ('_counters', ?1, ?2) ON CONFLICT(collection, key) DO UPDATE SET value = excluded.value", [collection, &next.to_string()])
            .map_err(storage_err)?;
        tx.commit().map_err(storage_err)?;
        Ok(next)
    }
}

/// HTTP through `reqwest` (rustls). The only place the application touches `reqwest`.
#[derive(Clone)]
pub struct ReqwestHttp {
    client: reqwest::Client,
}

impl ReqwestHttp {
    /// Default timeout 30 s (a request can override it with `HttpOptions::timeout_ms`).
    pub fn new() -> Self {
        Self::with_timeout(Duration::from_secs(30))
    }

    pub fn with_timeout(timeout: Duration) -> Self {
        Self { client: reqwest::Client::builder().timeout(timeout).user_agent(concat!("immersion-player/", env!("CARGO_PKG_VERSION"))).build().expect("reqwest client") }
    }

    async fn send(&self, mut req: reqwest::RequestBuilder, opts: &HttpOptions) -> Result<HttpResponse, PlatformError> {
        if let Some(ms) = opts.timeout_ms {
            req = req.timeout(Duration::from_millis(ms));
        }
        for (k, v) in &opts.headers {
            req = req.header(k, v);
        }
        let map = |e: reqwest::Error| if e.is_timeout() { PlatformError::Timeout } else { PlatformError::Network(e.to_string()) };
        let resp = req.send().await.map_err(map)?;
        let status = resp.status().as_u16();
        if let (Some(max), Some(len)) = (opts.max_bytes, resp.content_length()) {
            if len > max {
                return Err(PlatformError::TooLarge(max));
            }
        }
        let body = resp.bytes().await.map_err(map)?;
        if opts.max_bytes.is_some_and(|m| body.len() as u64 > m) {
            return Err(PlatformError::TooLarge(opts.max_bytes.unwrap_or(0)));
        }
        Ok(HttpResponse { status, body: body.to_vec() })
    }
}

impl Default for ReqwestHttp {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl HttpClient for ReqwestHttp {
    async fn get(&self, url: &str, opts: &HttpOptions) -> Result<HttpResponse, PlatformError> {
        self.send(self.client.get(url), opts).await
    }
    async fn post(&self, url: &str, body: &[u8], opts: &HttpOptions) -> Result<HttpResponse, PlatformError> {
        self.send(self.client.post(url).body(body.to_vec()), opts).await
    }
}

/// System clock; `sleep` is `tokio::time::sleep` (needs a tokio runtime with the time driver).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

#[async_trait::async_trait]
impl Clock for SystemClock {
    fn now_unix(&self) -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
    }
    fn now_millis(&self) -> u64 {
        static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64
    }
    async fn sleep(&self, millis: u64) {
        tokio::time::sleep(Duration::from_millis(millis)).await
    }
}
