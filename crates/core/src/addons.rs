//! Addon installation and queries.
//!
//! Nothing here talks to the network on construction: an addon is contacted only when the user
//! installs it or asks for sources / subtitles.

use std::sync::Arc;

use addon_protocol::{
    aggregate_catalog, aggregate_streams, aggregate_subtitles, normalize_base_url, Aggregate, AddonClient,
    ClientError, HealthTracker, InstalledAddon, Manifest, MetaPreview, Stream, Subtitle,
};
use serde::Serialize;
use thiserror::Error;
use url::Url;

use immersion_platform::Json;
use serde_json::json;

use crate::store::{Ctx, DbError};

#[derive(Debug, Error)]
pub enum AddonError {
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("unknown addon `{0}`")]
    Unknown(String),
}

/// What the "Addons" screen displays for one addon.
#[derive(Debug, Clone, Serialize)]
pub struct InstalledView {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub base_url: String,
    pub enabled: bool,
    pub resources: Vec<String>,
    pub last_ok: Option<i64>,
    pub last_error: Option<String>,
    pub consecutive_failures: u32,
    pub backing_off_for_secs: u64,
}

pub struct AddonManager {
    ctx: Ctx,
    client: AddonClient,
    health: HealthTracker,
}

impl AddonManager {
    pub fn new(ctx: Ctx, client: AddonClient) -> Self {
        let health = HealthTracker::with_default_backoff(Arc::clone(&ctx.clock));
        Self { ctx, client, health }
    }

    pub fn client(&self) -> &AddonClient {
        &self.client
    }

    /// Validates the manifest found at `url` and stores the addon. Re-installing the same id
    /// updates it. Nothing is stored if the manifest is invalid or unreachable.
    pub async fn install(&self, url: &str) -> Result<Manifest, AddonError> {
        let base = normalize_base_url(url)?;
        let manifest = self.client.manifest(&base).await?;
        let manifest_json = serde_json::to_string(&manifest).map_err(|e| DbError::Storage(e.to_string()))?;
        // re-installing keeps the original installation date and the enabled flag
        let previous = self.ctx.db.get("addons", &manifest.id).await?;
        let installed_at = previous.as_ref().and_then(|d| d["installed_at"].as_i64()).unwrap_or(self.ctx.now());
        let enabled = previous.as_ref().and_then(|d| d["enabled"].as_bool()).unwrap_or(true);
        let doc = json!({ "id": manifest.id, "base_url": base.as_str().trim_end_matches('/'), "manifest_json": manifest_json,
                          "enabled": enabled, "installed_at": installed_at, "last_ok": self.ctx.now(), "last_error": null });
        self.ctx.db.put("addons", &manifest.id, &doc).await?;
        self.health.record_success(&manifest.id);
        Ok(manifest)
    }

    pub async fn remove(&self, id: &str) -> Result<(), AddonError> {
        let existed = self.ctx.db.delete("addons", id).await?;
        self.health.forget(id);
        if !existed {
            return Err(AddonError::Unknown(id.into()));
        }
        Ok(())
    }

    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<(), AddonError> {
        let Some(mut doc) = self.ctx.db.get("addons", id).await? else {
            return Err(AddonError::Unknown(id.into()));
        };
        doc["enabled"] = Json::Bool(enabled);
        self.ctx.db.put("addons", id, &doc).await?;
        Ok(())
    }

    /// Every installed addon (enabled or not). Pure database read.
    pub async fn installed(&self) -> Result<Vec<InstalledAddon>, AddonError> {
        let rows = self.rows().await?;
        Ok(rows.into_iter().map(|r| r.addon).collect())
    }

    pub async fn list(&self) -> Result<Vec<InstalledView>, AddonError> {
        Ok(self
            .rows()
            .await?
            .into_iter()
            .map(|r| {
                let h = self.health.snapshot(&r.addon.manifest.id);
                InstalledView {
                    id: r.addon.manifest.id.clone(),
                    name: r.addon.manifest.name.clone(),
                    version: r.addon.manifest.version.clone(),
                    description: r.addon.manifest.description.clone(),
                    base_url: r.addon.base_url.to_string(),
                    enabled: r.addon.enabled,
                    resources: r.addon.manifest.resources.iter().map(|x| x.name.as_str().to_string()).collect(),
                    last_ok: r.last_ok,
                    last_error: h.as_ref().and_then(|h| h.last_error.clone()).or(r.last_error),
                    consecutive_failures: h.as_ref().map(|h| h.consecutive_failures).unwrap_or(0),
                    backing_off_for_secs: h.map(|h| h.backing_off_for_secs).unwrap_or(0),
                }
            })
            .collect())
    }

    /// Sources for `kind`/`id` from every enabled addon (explicit user action: "Watch").
    pub async fn streams(&self, kind: &str, id: &str) -> Result<Aggregate<Stream>, AddonError> {
        let addons = self.installed().await?;
        let agg = aggregate_streams(&self.client, &addons, &self.health, kind, id).await;
        self.persist_health(&agg.failures, &addons).await?;
        Ok(agg)
    }

    /// [`streams`](Self::streams) for a title with several identifiers, in order of preference (each addon gets the first it handles).
    pub async fn streams_multi(&self, kind: &str, ids: &[String]) -> Result<Aggregate<Stream>, AddonError> {
        let addons = self.installed().await?;
        let agg = addon_protocol::aggregate_streams_multi(&self.client, &addons, &self.health, kind, ids).await;
        self.persist_health(&agg.failures, &addons).await?;
        Ok(agg)
    }

    pub async fn subtitles_multi(&self, kind: &str, ids: &[String]) -> Result<Aggregate<Subtitle>, AddonError> {
        let addons = self.installed().await?;
        let agg = addon_protocol::aggregate_subtitles_multi(&self.client, &addons, &self.health, kind, ids).await;
        self.persist_health(&agg.failures, &addons).await?;
        Ok(agg)
    }

    pub async fn subtitles(&self, kind: &str, id: &str) -> Result<Aggregate<Subtitle>, AddonError> {
        let addons = self.installed().await?;
        let agg = aggregate_subtitles(&self.client, &addons, &self.health, kind, id).await;
        self.persist_health(&agg.failures, &addons).await?;
        Ok(agg)
    }

    pub async fn catalog(&self, kind: &str, catalog_id: &str) -> Result<Aggregate<MetaPreview>, AddonError> {
        let addons = self.installed().await?;
        let agg = aggregate_catalog(&self.client, &addons, &self.health, kind, catalog_id).await;
        self.persist_health(&agg.failures, &addons).await?;
        Ok(agg)
    }

    async fn persist_health(&self, failures: &[addon_protocol::AddonFailure], addons: &[InstalledAddon]) -> Result<(), AddonError> {
        for a in addons.iter().filter(|a| a.enabled) {
            let id = &a.manifest.id;
            let Some(mut doc) = self.ctx.db.get("addons", id).await? else { continue };
            match failures.iter().find(|f| &f.addon_id == id) {
                Some(f) => doc["last_error"] = Json::String(f.message.clone()),
                None => {
                    doc["last_ok"] = json!(self.ctx.now());
                    doc["last_error"] = Json::Null;
                }
            }
            self.ctx.db.put("addons", id, &doc).await?;
        }
        Ok(())
    }

    async fn rows(&self) -> Result<Vec<AddonRow>, AddonError> {
        let mut docs: Vec<Json> = self.ctx.db.list("addons", "").await?.into_iter().map(|(_, d)| d).collect();
        docs.sort_by(|a, b| (a["installed_at"].as_i64(), a["id"].as_str()).cmp(&(b["installed_at"].as_i64(), b["id"].as_str())));
        let mut out = Vec::new();
        for d in docs {
            let (Ok(base_url), Ok(manifest)) = (Url::parse(d["base_url"].as_str().unwrap_or("")), serde_json::from_str::<Manifest>(d["manifest_json"].as_str().unwrap_or(""))) else {
                tracing::warn!("ignoring an addon row that cannot be read");
                continue;
            };
            out.push(AddonRow {
                addon: InstalledAddon { base_url, manifest, enabled: d["enabled"].as_bool().unwrap_or(true) },
                last_ok: d["last_ok"].as_i64(),
                last_error: d["last_error"].as_str().map(String::from),
            });
        }
        Ok(out)
    }
}

struct AddonRow {
    addon: InstalledAddon,
    last_ok: Option<i64>,
    last_error: Option<String>,
}
