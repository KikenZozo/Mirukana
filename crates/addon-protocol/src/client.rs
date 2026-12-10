//! HTTP client for the addon endpoints.

use std::sync::Arc;
use std::time::Duration;

use immersion_platform::{HttpClient, HttpOptions, PlatformError};
use serde::de::DeserializeOwned;
use thiserror::Error;
use url::Url;

use crate::manifest::{Manifest, ManifestError};
use crate::types::{CatalogResponse, Meta, MetaPreview, MetaResponse, Stream, StreamsResponse, Subtitle, SubtitlesResponse};

/// Client settings.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Timeout of every request (default 8 s).
    pub timeout: Duration,
    /// Largest accepted response body.
    pub max_body_bytes: usize,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self { timeout: Duration::from_secs(8), max_body_bytes: 2 * 1024 * 1024 }
    }
}

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("invalid addon URL: {0}")]
    InvalidUrl(String),
    #[error("the addon did not answer within {0:?}")]
    Timeout(Duration),
    #[error("the addon answered with HTTP {0}")]
    Status(u16),
    #[error("network error: {0}")]
    Network(String),
    #[error("the addon sent a malformed answer: {0}")]
    Malformed(String),
    #[error("the answer is larger than {0} bytes")]
    TooLarge(usize),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
}

/// Parsed list plus the number of entries that had to be dropped because they were malformed.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed<T> {
    pub items: Vec<T>,
    pub skipped: usize,
}

/// Normalises what the user typed: removes a trailing `/manifest.json` and `/`, and only accepts
/// `https` (or `http` towards a loopback address, for local development).
pub fn normalize_base_url(input: &str) -> Result<Url, ClientError> {
    let mut s = input.trim().to_string();
    if let Some(stripped) = s.strip_suffix("/manifest.json") {
        s = stripped.to_string();
    }
    let s = s.trim_end_matches('/').to_string();
    let url = Url::parse(&s).map_err(|e| ClientError::InvalidUrl(format!("{input}: {e}")))?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1" | "[::1]"));
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        other => {
            return Err(ClientError::InvalidUrl(format!(
                "scheme `{other}` is not allowed (https only, http for localhost)"
            )))
        }
    }
    if url.username() != "" || url.password().is_some() {
        return Err(ClientError::InvalidUrl("credentials in the URL are not allowed".into()));
    }
    Ok(url)
}

/// Talks to addons through the platform [`HttpClient`].
#[derive(Clone)]
pub struct AddonClient {
    http: Arc<dyn HttpClient>,
    config: ClientConfig,
}

impl AddonClient {
    pub fn new(http: Arc<dyn HttpClient>, config: ClientConfig) -> Self {
        Self { http, config }
    }

    pub fn config(&self) -> &ClientConfig {
        &self.config
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, ClientError> {
        let opts = HttpOptions::default().timeout(self.config.timeout.as_millis() as u64).max_bytes(self.config.max_body_bytes as u64);
        let resp = self.http.get(url, &opts).await.map_err(|e| match e {
            PlatformError::Timeout => ClientError::Timeout(self.config.timeout),
            PlatformError::TooLarge(_) => ClientError::TooLarge(self.config.max_body_bytes),
            other => ClientError::Network(other.to_string()),
        })?;
        if !resp.is_success() {
            return Err(ClientError::Status(resp.status));
        }
        if resp.body.len() > self.config.max_body_bytes {
            return Err(ClientError::TooLarge(self.config.max_body_bytes));
        }
        serde_json::from_slice(&resp.body).map_err(|e| ClientError::Malformed(e.to_string()))
    }

    fn endpoint(base: &Url, resource: &str, kind: &str, id: &str) -> String {
        format!(
            "{}/{resource}/{}/{}.json",
            base.as_str().trim_end_matches('/'),
            urlencoding::encode(kind),
            urlencoding::encode(id)
        )
    }

    /// `GET {baseUrl}/manifest.json`, validated.
    pub async fn manifest(&self, base: &Url) -> Result<Manifest, ClientError> {
        let url = format!("{}/manifest.json", base.as_str().trim_end_matches('/'));
        // parse through serde_json::Value first so that schema errors are reported as such
        let value: serde_json::Value = self.get(&url).await?;
        let manifest: Manifest =
            serde_json::from_value(value).map_err(|e| ManifestError::Schema(e.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// `GET {baseUrl}/catalog/{type}/{id}.json`
    pub async fn catalog(&self, base: &Url, kind: &str, id: &str) -> Result<Vec<MetaPreview>, ClientError> {
        let r: CatalogResponse = self.get(&Self::endpoint(base, "catalog", kind, id)).await?;
        Ok(r.metas)
    }

    /// `GET {baseUrl}/meta/{type}/{id}.json`
    pub async fn meta(&self, base: &Url, kind: &str, id: &str) -> Result<Meta, ClientError> {
        let r: MetaResponse = self.get(&Self::endpoint(base, "meta", kind, id)).await?;
        Ok(r.meta)
    }

    /// `GET {baseUrl}/stream/{type}/{id}.json`. Malformed entries are dropped, not fatal.
    pub async fn streams(&self, base: &Url, kind: &str, id: &str) -> Result<Parsed<Stream>, ClientError> {
        let r: StreamsResponse = self.get(&Self::endpoint(base, "stream", kind, id)).await?;
        let total = r.streams.len();
        let items: Vec<Stream> = r
            .streams
            .into_iter()
            .filter_map(|v| serde_json::from_value::<Stream>(v).ok())
            .filter(|s| s.dedup_key().is_some())
            .collect();
        let skipped = total - items.len();
        Ok(Parsed { items, skipped })
    }

    /// `GET {baseUrl}/subtitles/{type}/{id}.json`. Malformed entries are dropped, not fatal.
    pub async fn subtitles(&self, base: &Url, kind: &str, id: &str) -> Result<Parsed<Subtitle>, ClientError> {
        let r: SubtitlesResponse = self.get(&Self::endpoint(base, "subtitles", kind, id)).await?;
        let total = r.subtitles.len();
        let items: Vec<Subtitle> = r
            .subtitles
            .into_iter()
            .filter_map(|v| serde_json::from_value::<Subtitle>(v).ok())
            .filter(|s| !s.url.is_empty())
            .collect();
        let skipped = total - items.len();
        Ok(Parsed { items, skipped })
    }
}
