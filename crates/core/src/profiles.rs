//! Profiles. A profile scopes the library, the flashcards, the statistics and the preferences.
//! Without a Supporter licence only the default profile is usable.

use immersion_platform::{id_key, Json};
use serde_json::json;
use licensing::{Feature, FeatureGate};
use serde::Serialize;

use crate::store::{Ctx, PROFILE_SCOPED};
use crate::error::{FeatureError, FeatureResult};

pub const DEFAULT_PROFILE_ID: i64 = 1;
const ACTIVE_KEY: &str = "active_profile";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Profile {
    pub id: i64,
    pub name: String,
    pub jlpt_level: Option<u8>,
    pub created_at: i64,
    pub is_default: bool,
}

pub struct Profiles {
    ctx: Ctx,
}

fn profile_of(doc: &Json) -> Profile {
    Profile {
        id: doc["id"].as_i64().unwrap_or(0),
        name: doc["name"].as_str().unwrap_or("").to_string(),
        jlpt_level: doc["jlpt_level"].as_i64().map(|v| v as u8),
        created_at: doc["created_at"].as_i64().unwrap_or(0),
        is_default: doc["is_default"].as_bool().unwrap_or(false),
    }
}

impl Profiles {
    pub fn new(ctx: Ctx) -> Self {
        Self { ctx }
    }

    pub async fn list(&self) -> FeatureResult<Vec<Profile>> {
        Ok(self.ctx.db.list("profiles", "").await?.iter().map(|(_, d)| profile_of(d)).collect())
    }

    pub async fn create(&self, gate: &FeatureGate, name: &str, jlpt_level: Option<u8>) -> FeatureResult<Profile> {
        if !gate.is_enabled(Feature::MultipleProfiles) {
            return Err(FeatureError::Locked(Feature::MultipleProfiles.key()));
        }
        let name = name.trim();
        if name.is_empty() {
            return Err(FeatureError::Invalid("profile name is empty".into()));
        }
        if matches!(jlpt_level, Some(l) if !(1..=5).contains(&l)) {
            return Err(FeatureError::Invalid("jlpt_level must be between 1 (N1) and 5 (N5)".into()));
        }
        let id = self.list().await?.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        let now = self.ctx.now();
        let doc = json!({ "id": id, "name": name, "jlpt_level": jlpt_level, "created_at": now, "is_default": false });
        self.ctx.db.put("profiles", &id_key(id), &doc).await?;
        Ok(Profile { id, name: name.into(), jlpt_level, created_at: now, is_default: false })
    }

    /// Deleting a profile deletes its data. The default profile cannot be deleted.
    pub async fn delete(&self, id: i64) -> FeatureResult<()> {
        if id == DEFAULT_PROFILE_ID {
            return Err(FeatureError::Invalid("the default profile cannot be deleted".into()));
        }
        self.ctx.db.delete("profiles", &id_key(id)).await?;
        let prefix = format!("{}:", id_key(id));
        for collection in PROFILE_SCOPED {
            self.ctx.db.delete_prefix(collection, &prefix).await?;
        }
        if self.stored_active().await? == id {
            self.ctx.db.put_setting(ACTIVE_KEY, &DEFAULT_PROFILE_ID.to_string()).await?;
        }
        Ok(())
    }

    async fn stored_active(&self) -> FeatureResult<i64> {
        Ok(self.ctx.db.get_setting(ACTIVE_KEY).await?.and_then(|s| s.parse().ok()).unwrap_or(DEFAULT_PROFILE_ID))
    }

    /// The profile in use. If the licence lapsed while another profile was selected, the default
    /// profile is used again (the other profile's data is kept, just not reachable).
    pub async fn active(&self, gate: &FeatureGate) -> FeatureResult<i64> {
        let id = self.stored_active().await?;
        if id != DEFAULT_PROFILE_ID && !gate.is_enabled(Feature::MultipleProfiles) {
            return Ok(DEFAULT_PROFILE_ID);
        }
        let exists = self.ctx.db.get("profiles", &id_key(id)).await?.is_some();
        Ok(if exists { id } else { DEFAULT_PROFILE_ID })
    }

    pub async fn set_active(&self, gate: &FeatureGate, id: i64) -> FeatureResult<()> {
        if id != DEFAULT_PROFILE_ID && !gate.is_enabled(Feature::MultipleProfiles) {
            return Err(FeatureError::Locked(Feature::MultipleProfiles.key()));
        }
        if self.ctx.db.get("profiles", &id_key(id)).await?.is_none() {
            return Err(FeatureError::Invalid("unknown profile".into()));
        }
        self.ctx.db.put_setting(ACTIVE_KEY, &id.to_string()).await?;
        Ok(())
    }

    /// Per-profile preference.
    pub async fn set_pref(&self, profile_id: i64, key: &str, value: &str) -> FeatureResult<()> {
        self.ctx.db.put("profile_settings", &format!("{}:{key}", id_key(profile_id)), &Json::String(value.to_string())).await?;
        Ok(())
    }

    pub async fn get_pref(&self, profile_id: i64, key: &str) -> FeatureResult<Option<String>> {
        Ok(self.ctx.db.get("profile_settings", &format!("{}:{key}", id_key(profile_id))).await?.and_then(|v| v.as_str().map(String::from)))
    }
}
