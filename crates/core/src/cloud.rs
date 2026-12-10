//! Cloud sync — **interface only**. No backend exists in this iteration: the default
//! implementation, [`NoopCloudSync`], always answers `NotConfigured`. A future backend implements
//! [`CloudSync`]. Supporter feature [`Feature::CloudSync`].

use licensing::{Feature, FeatureGate};
use serde::Serialize;

use crate::store::Ctx;
use crate::error::{FeatureError, FeatureResult};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum SyncStatus {
    NotConfigured,
    Pending,
    Synced { last_sync_unix: i64 },
    Error(String),
}

pub trait CloudSync: Send + Sync {
    fn push(&self) -> SyncStatus;
    fn pull(&self) -> SyncStatus;
    fn status(&self) -> SyncStatus;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopCloudSync;

impl CloudSync for NoopCloudSync {
    fn push(&self) -> SyncStatus {
        SyncStatus::NotConfigured
    }
    fn pull(&self) -> SyncStatus {
        SyncStatus::NotConfigured
    }
    fn status(&self) -> SyncStatus {
        SyncStatus::NotConfigured
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncConfig {
    pub backend_url: String,
    pub has_token: bool,
}

pub struct CloudSettings {
    ctx: Ctx,
    backend: Box<dyn CloudSync>,
}

impl CloudSettings {
    pub fn new(ctx: Ctx) -> Self {
        Self { ctx, backend: Box::new(NoopCloudSync) }
    }

    pub fn with_backend(ctx: Ctx, backend: Box<dyn CloudSync>) -> Self {
        Self { ctx, backend }
    }

    pub async fn config(&self) -> FeatureResult<SyncConfig> {
        Ok(SyncConfig {
            backend_url: self.ctx.db.get_setting("sync_url").await?.unwrap_or_default(),
            has_token: self.ctx.db.get_setting("sync_token").await?.is_some_and(|t| !t.is_empty()),
        })
    }

    /// Saves the backend URL and token (locked without a licence).
    /// Note: the token is kept in the local database as-is until a real backend exists.
    pub async fn configure(&self, gate: &FeatureGate, url: &str, token: &str) -> FeatureResult<()> {
        if !gate.is_enabled(Feature::CloudSync) {
            return Err(FeatureError::Locked(Feature::CloudSync.key()));
        }
        let u = url::Url::parse(url.trim()).map_err(|e| FeatureError::Invalid(format!("invalid URL: {e}")))?;
        if !matches!(u.scheme(), "https" | "http") {
            return Err(FeatureError::Invalid("the backend URL must be http(s)".into()));
        }
        self.ctx.db.put_setting("sync_url", u.as_str()).await?;
        self.ctx.db.put_setting("sync_token", token.trim()).await?;
        Ok(())
    }

    /// Without a licence the answer is always `NotConfigured`.
    pub fn status(&self, gate: &FeatureGate) -> SyncStatus {
        if !gate.is_enabled(Feature::CloudSync) {
            return SyncStatus::NotConfigured;
        }
        self.backend.status()
    }

    pub fn push(&self, gate: &FeatureGate) -> FeatureResult<SyncStatus> {
        if !gate.is_enabled(Feature::CloudSync) {
            return Err(FeatureError::Locked(Feature::CloudSync.key()));
        }
        Ok(self.backend.push())
    }

    pub fn pull(&self, gate: &FeatureGate) -> FeatureResult<SyncStatus> {
        if !gate.is_enabled(Feature::CloudSync) {
            return Err(FeatureError::Locked(Feature::CloudSync.key()));
        }
        Ok(self.backend.pull())
    }
}
