//! AniList (public, free GraphQL API): the legal "beautiful catalogue" layer. Independent of the
//! addons: it provides metadata (titles, posters, synopsis, genres), never a source.

use std::sync::Arc;

use immersion_platform::{HttpClient, HttpOptions, PlatformError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

use crate::store::{Ctx, DbError};

pub const ANILIST_ENDPOINT: &str = "https://graphql.anilist.co";

#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("AniList is unreachable: {0}")]
    Network(String),
    #[error("AniList answered with an error: {0}")]
    Api(String),
    #[error(transparent)]
    Db(#[from] DbError),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AniMedia {
    pub id: u32,
    pub title_romaji: String,
    pub title_english: String,
    pub title_native: String,
    pub cover_url: String,
    pub banner_url: String,
    pub description: String,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub year: Option<u32>,
    pub format: String,
    pub episodes: Option<u32>,
    pub average_score: Option<u32>,
    pub jlpt: JlptEstimate,
}

/// Rough difficulty estimate. AniList has no such field: this is a heuristic from genres/tags,
/// clearly labelled as an estimate in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JlptEstimate {
    /// `N5` (easiest) … `N1`.
    pub level: String,
    pub is_estimate: bool,
}

/// Heuristic: children's / school / slice-of-life are easier; historical, political, military,
/// psychological and mythological series use more formal and literary Japanese.
pub fn estimate_jlpt(genres: &[String], tags: &[String]) -> JlptEstimate {
    let has = |names: &[&str]| {
        genres.iter().chain(tags.iter()).any(|g| names.iter().any(|n| g.eq_ignore_ascii_case(n)))
    };
    let mut score: i32 = 3; // N3 by default
    if has(&["Kids", "Iyashikei"]) {
        score -= 2;
    }
    if has(&["School", "School Club", "Slice of Life", "Cute Girls Doing Cute Things", "Comedy"]) {
        score -= 1;
    }
    if has(&["Romance", "Sports", "Music"]) {
        score += 0;
    }
    if has(&["Mystery", "Psychological", "Sci-Fi", "Fantasy", "Supernatural", "Thriller", "Horror"]) {
        score += 1;
    }
    if has(&["Historical", "Samurai", "Politics", "Military", "Mythology", "Philosophy", "Law", "Economics"]) {
        score += 2;
    }
    let level = match score.clamp(1, 5) {
        1 => "N5",
        2 => "N4",
        3 => "N3",
        4 => "N2",
        _ => "N1",
    };
    JlptEstimate { level: level.into(), is_estimate: true }
}

const FIELDS: &str = "id title { romaji english native } coverImage { extraLarge large } bannerImage \
    description(asHtml: false) genres tags { name } seasonYear startDate { year } format episodes averageScore";

fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&quot;", "\"").replace("&amp;", "&").replace("&#039;", "'").trim().to_string()
}

pub(crate) fn parse_media(m: &Value) -> Option<AniMedia> {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let genres: Vec<String> = m["genres"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    let tags: Vec<String> = m["tags"].as_array().map(|a| a.iter().filter_map(|x| x["name"].as_str().map(String::from)).collect()).unwrap_or_default();
    let cover = if m["coverImage"]["extraLarge"].is_string() { s(&m["coverImage"]["extraLarge"]) } else { s(&m["coverImage"]["large"]) };
    Some(AniMedia {
        id: m["id"].as_u64()? as u32,
        title_romaji: s(&m["title"]["romaji"]),
        title_english: s(&m["title"]["english"]),
        title_native: s(&m["title"]["native"]),
        cover_url: cover,
        banner_url: s(&m["bannerImage"]),
        description: strip_html(&s(&m["description"])),
        year: m["seasonYear"].as_u64().or_else(|| m["startDate"]["year"].as_u64()).map(|y| y as u32),
        format: s(&m["format"]),
        episodes: m["episodes"].as_u64().map(|e| e as u32),
        average_score: m["averageScore"].as_u64().map(|e| e as u32),
        jlpt: estimate_jlpt(&genres, &tags),
        genres,
        tags,
    })
}

/// Criteria applied locally on already fetched titles.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub genre: Option<String>,
    pub jlpt: Option<String>,
    pub year: Option<u32>,
}

pub fn apply_filter(list: Vec<AniMedia>, f: &Filter) -> Vec<AniMedia> {
    list.into_iter()
        .filter(|m| f.genre.as_ref().is_none_or(|g| m.genres.iter().any(|x| x.eq_ignore_ascii_case(g))))
        .filter(|m| f.jlpt.as_ref().is_none_or(|l| m.jlpt.level.eq_ignore_ascii_case(l)))
        .filter(|m| f.year.is_none_or(|y| m.year == Some(y)))
        .collect()
}

/// Result with provenance, so the UI can say "offline, showing cached data".
#[derive(Debug, Clone, Serialize)]
pub struct CatalogPage {
    pub items: Vec<AniMedia>,
    /// True when the network failed and an expired cache entry was served instead.
    pub stale: bool,
    pub from_cache: bool,
}

/// AniList client + cache (in the application database) with a configurable TTL.
pub struct Catalog {
    ctx: Ctx,
    http: Arc<dyn HttpClient>,
    endpoint: String,
    ttl_secs: i64,
}

impl Catalog {
    pub fn new(ctx: Ctx, http: Arc<dyn HttpClient>, ttl_secs: i64) -> Self {
        Self::with_endpoint(ctx, http, ttl_secs, ANILIST_ENDPOINT)
    }

    pub fn with_endpoint(ctx: Ctx, http: Arc<dyn HttpClient>, ttl_secs: i64, endpoint: &str) -> Self {
        Self { ctx, http, endpoint: endpoint.to_string(), ttl_secs }
    }

    async fn query(&self, query: &str, vars: Value) -> Result<Value, CatalogError> {
        let body = json!({ "query": query, "variables": vars }).to_string();
        let opts = HttpOptions::default().timeout(12_000).max_bytes(8 * 1024 * 1024).header("Content-Type", "application/json").header("Accept", "application/json");
        let resp = self.http.post(&self.endpoint, body.as_bytes(), &opts).await.map_err(|e| match e {
            PlatformError::Timeout => CatalogError::Network("timeout".into()),
            other => CatalogError::Network(other.to_string()),
        })?;
        if !resp.is_success() {
            return Err(CatalogError::Api(format!("HTTP {}", resp.status)));
        }
        let v: Value = serde_json::from_slice(&resp.body).map_err(|e| CatalogError::Api(e.to_string()))?;
        if let Some(err) = v.get("errors") {
            return Err(CatalogError::Api(err.to_string()));
        }
        Ok(v)
    }

    async fn cache_get(&self, key: &str) -> Result<Option<(Vec<AniMedia>, i64)>, CatalogError> {
        let Some(doc) = self.ctx.db.get("meta_cache", key).await? else { return Ok(None) };
        let items = serde_json::from_str::<Vec<AniMedia>>(doc["json"].as_str().unwrap_or("")).ok();
        Ok(items.map(|l| (l, doc["fetched_at"].as_i64().unwrap_or(0))))
    }

    async fn cache_put(&self, key: &str, items: &[AniMedia]) -> Result<(), CatalogError> {
        let json = serde_json::to_string(items).map_err(|e| DbError::Storage(e.to_string()))?;
        self.ctx.db.put("meta_cache", key, &json!({ "json": json, "fetched_at": self.ctx.now() })).await?;
        Ok(())
    }

    /// Cache first (within TTL), then network; on network failure an expired entry is served
    /// marked `stale`.
    async fn cached<F, Fut>(&self, key: &str, fetch: F) -> Result<CatalogPage, CatalogError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Vec<AniMedia>, CatalogError>>,
    {
        let cached = self.cache_get(key).await?;
        if let Some((items, at)) = &cached {
            if self.ctx.now() - at < self.ttl_secs {
                return Ok(CatalogPage { items: items.clone(), stale: false, from_cache: true });
            }
        }
        match fetch().await {
            Ok(items) => {
                self.cache_put(key, &items).await?;
                Ok(CatalogPage { items, stale: false, from_cache: false })
            }
            Err(e) => match cached {
                Some((items, _)) => Ok(CatalogPage { items, stale: true, from_cache: true }),
                None => Err(e),
            },
        }
    }

    async fn page(&self, search: Option<&str>, sort: &str, page: u32) -> Result<Vec<AniMedia>, CatalogError> {
        let q = format!(
            "query($page:Int,$search:String){{ Page(page:$page, perPage:30){{ media(type: ANIME, isAdult: false, sort: [{sort}], search: $search) {{ {FIELDS} }} }} }}"
        );
        let v = self.query(&q, json!({ "page": page.max(1), "search": search })).await?;
        Ok(v["data"]["Page"]["media"].as_array().map(|a| a.iter().filter_map(parse_media).collect()).unwrap_or_default())
    }

    pub async fn trending(&self, page: u32) -> Result<CatalogPage, CatalogError> {
        self.cached(&format!("trending:{page}"), || self.page(None, "TRENDING_DESC", page)).await
    }

    pub async fn search(&self, text: &str) -> Result<CatalogPage, CatalogError> {
        let t = text.trim().to_lowercase();
        self.cached(&format!("search:{t}"), || self.page(Some(text.trim()), "SEARCH_MATCH", 1)).await
    }

    pub async fn by_id(&self, id: u32) -> Result<Option<AniMedia>, CatalogError> {
        let page = self
            .cached(&format!("id:{id}"), || async move {
                let q = format!("query($id:Int){{ Media(id:$id, type: ANIME) {{ {FIELDS} }} }}");
                let v = self.query(&q, json!({ "id": id })).await?;
                Ok(parse_media(&v["data"]["Media"]).into_iter().collect())
            })
            .await?;
        Ok(page.items.into_iter().next())
    }
}
