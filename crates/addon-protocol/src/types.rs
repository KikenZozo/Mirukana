//! Payloads returned by the addon endpoints.

use serde::{Deserialize, Serialize};

/// Entry of a catalog (`/catalog/{type}/{id}.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaPreview {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
}

/// Detailed sheet (`/meta/{type}/{id}.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
}

/// A playable source (`/stream/{type}/{id}.json`).
///
/// The client only *plays* `url` sources. `infoHash` sources are parsed and de-duplicated but are
/// not resolved by this application version.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Stream {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, rename = "infoHash", skip_serializing_if = "Option::is_none")]
    pub info_hash: Option<String>,
    #[serde(default, rename = "fileIdx", skip_serializing_if = "Option::is_none")]
    pub file_idx: Option<u32>,
    /// Where to find peers for an `infoHash` source (Stremio protocol): `tracker:<announce url>` and `dht:<infohash>` entries.
    /// Untrusted text; the player validates it before using it (`immersion_torrent::trackers_from_sources`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// Optional hints an addon may give so that clients can filter and sort (protocol v1 extension).
    /// Size of the file in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Number of peers sharing a hash source (protocol v1 extension). When absent the player reads it from the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seeders: Option<u32>,
    /// Publication date, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<i64>,
    /// Languages of the subtitles that come with the source (ISO 639).
    #[serde(default, rename = "subLangs", skip_serializing_if = "Vec::is_empty")]
    pub sub_langs: Vec<String>,
    /// Filled in by the aggregator: the addon the stream came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addon_id: Option<String>,
}

impl Stream {
    /// Key used to de-duplicate: `infoHash` + `fileIdx` for hash sources, the URL otherwise.
    ///
    /// An absent `fileIdx` means "the largest file" for the player, which is **not** the same source as `fileIdx: 0`
    /// (in a pack the largest file is rarely the first one), so the two get different keys.
    pub fn dedup_key(&self) -> Option<String> {
        if let Some(h) = &self.info_hash {
            let file = self.file_idx.map_or_else(|| "largest".to_string(), |i| i.to_string());
            return Some(format!("hash:{}:{file}", h.to_lowercase()));
        }
        self.url.as_ref().map(|u| format!("url:{u}"))
    }

    /// A stream the player can open directly.
    pub fn is_playable(&self) -> bool {
        self.url.as_deref().is_some_and(|u| u.starts_with("http://") || u.starts_with("https://"))
    }
}

/// A subtitle track (`/subtitles/{type}/{id}.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Subtitle {
    pub id: String,
    pub url: String,
    /// ISO 639 language code (`jpn`, `ja`, `eng`, …).
    pub lang: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addon_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(not(feature = "client"), allow(dead_code))]
pub(crate) struct CatalogResponse {
    pub metas: Vec<MetaPreview>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(not(feature = "client"), allow(dead_code))]
pub(crate) struct MetaResponse {
    pub meta: Meta,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(not(feature = "client"), allow(dead_code))]
pub(crate) struct StreamsResponse {
    pub streams: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(not(feature = "client"), allow(dead_code))]
pub(crate) struct SubtitlesResponse {
    pub subtitles: Vec<serde_json::Value>,
}
