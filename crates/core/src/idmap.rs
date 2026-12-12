//! Identifier mapping: AniList (the catalogue) → the identifiers addons understand.
//!
//! Source addons of the Stremio family key their answers on IMDb (`tt…`) or Kitsu (`kitsu:<id>[:<episode>]`) ids, never
//! on AniList ids, so an AniList title has to be translated before an addon can be asked anything. The mapping comes from a
//! public metadata service (Kitsu's `mappings` endpoint) and is **only requested when the user presses "Regarder"**; the answer
//! is stored, so the same title is never looked up twice. It is metadata, not a source: the service is not an addon and
//! knows nothing about the sources.
//!
//! If the mapping cannot be had (service down, title unknown) the AniList id is still sent: addons that understand it
//! answer, the others are not queried, and the UI says so.

use std::sync::Arc;

use immersion_platform::{HttpClient, HttpOptions};
use serde_json::{json, Value};

use crate::store::Ctx;

/// Kitsu's public JSON:API. Override with `IMMERSION_ID_MAP_ENDPOINT` (tests, mirrors).
pub const DEFAULT_ENDPOINT: &str = "https://kitsu.io/api/edge";

#[derive(Clone)]
pub struct IdMap {
    ctx: Ctx,
    http: Arc<dyn HttpClient>,
    endpoint: String,
}

/// Outcome of a mapping attempt, as the UI reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mapping {
    Kitsu(String),
    /// The service answered: this title has no Kitsu counterpart.
    Unknown,
    /// The service could not be reached or answered something unusable.
    Unavailable(String),
}

impl IdMap {
    pub fn new(ctx: Ctx, http: Arc<dyn HttpClient>, endpoint: &str) -> Self {
        Self { ctx, http, endpoint: endpoint.trim_end_matches('/').to_string() }
    }

    /// Kitsu id of an AniList anime. Stored answers are used first; only a miss reaches the network.
    pub async fn kitsu_id(&self, anilist_id: u32) -> Mapping {
        let key = format!("anilist:{anilist_id}");
        if let Ok(Some(doc)) = self.ctx.db.get("idmap", &key).await {
            if let Some(k) = doc["kitsu"].as_str() {
                return Mapping::Kitsu(k.to_string());
            }
        }
        let url = match self.url(anilist_id) {
            Ok(u) => u,
            Err(m) => return Mapping::Unavailable(m),
        };
        let opts = HttpOptions::default().timeout(8_000).max_bytes(512 * 1024).header("Accept", "application/vnd.api+json");
        let resp = match self.http.get(&url, &opts).await {
            Ok(r) => r,
            Err(e) => return Mapping::Unavailable(e.to_string()),
        };
        if !resp.is_success() {
            return Mapping::Unavailable(format!("the mapping service answered HTTP {}", resp.status));
        }
        match parse_mapping(&resp.body) {
            Ok(Some(k)) => {
                let _ = self.ctx.db.put("idmap", &key, &json!({ "kitsu": k })).await;
                Mapping::Kitsu(k)
            }
            Ok(None) => Mapping::Unknown,
            Err(m) => Mapping::Unavailable(m),
        }
    }

    fn url(&self, anilist_id: u32) -> Result<String, String> {
        let mut u = url::Url::parse(&format!("{}/mappings", self.endpoint)).map_err(|e| format!("invalid mapping endpoint: {e}"))?;
        if !matches!(u.scheme(), "http" | "https") {
            return Err("the mapping endpoint must be http(s)".into());
        }
        u.query_pairs_mut()
            .append_pair("filter[externalSite]", "anilist/anime")
            .append_pair("filter[externalId]", &anilist_id.to_string())
            .append_pair("include", "item");
        Ok(u.to_string())
    }
}

/// Kitsu id out of a `mappings` JSON:API answer. `Ok(None)` = valid answer without a match.
pub fn parse_mapping(body: &[u8]) -> Result<Option<String>, String> {
    let v: Value = serde_json::from_slice(body).map_err(|e| format!("unreadable mapping answer: {e}"))?;
    let data = v["data"].as_array().ok_or("unexpected mapping answer (no `data`)")?;
    for m in data {
        let item = &m["relationships"]["item"]["data"];
        if item["type"] == "anime" {
            if let Some(id) = item["id"].as_str().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())) {
                return Ok(Some(id.to_string()));
            }
        }
    }
    Ok(None)
}

/// The identifiers to ask addons about, in order of preference: `kitsu:<id>[:<episode>]` first (what the common source
/// addons key on), then `anilist:<id>[:<episode>]` for the addons that speak AniList. No episode for a film.
pub fn addon_ids(anilist_id: u32, kitsu: Option<&str>, episode: Option<u32>) -> Vec<String> {
    let suffix = episode.map(|e| format!(":{e}")).unwrap_or_default();
    let mut ids = Vec::new();
    if let Some(k) = kitsu {
        ids.push(format!("kitsu:{k}{suffix}"));
    }
    ids.push(format!("anilist:{anilist_id}{suffix}"));
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_answers() {
        let ok = br#"{"data":[{"id":"1","type":"mappings","attributes":{"externalSite":"anilist/anime","externalId":"16498"},"relationships":{"item":{"data":{"type":"anime","id":"7442"}}}}]}"#;
        assert_eq!(parse_mapping(ok).unwrap().as_deref(), Some("7442"));
        assert_eq!(parse_mapping(br#"{"data":[]}"#).unwrap(), None);
        assert_eq!(parse_mapping(br#"{"data":[{"relationships":{"item":{"data":{"type":"manga","id":"5"}}}}]}"#).unwrap(), None, "only anime");
        assert_eq!(parse_mapping(br#"{"data":[{"relationships":{"item":{"data":{"type":"anime","id":"../x"}}}}]}"#).unwrap(), None, "the id must be numeric: it ends up in an addon URL");
        assert!(parse_mapping(b"<html>").is_err());
        assert!(parse_mapping(br#"{"errors":[]}"#).is_err());
    }

    #[test]
    fn identifiers_for_addons() {
        assert_eq!(addon_ids(16498, Some("7442"), Some(3)), ["kitsu:7442:3", "anilist:16498:3"]);
        assert_eq!(addon_ids(16498, None, Some(3)), ["anilist:16498:3"]);
        assert_eq!(addon_ids(1, Some("2"), None), ["kitsu:2", "anilist:1"], "a film has no episode");
    }
}
