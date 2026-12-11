//! Online subtitle sources the user can search **by pressing a button** (never in the background):
//!
//! * **Jimaku** (`jimaku.cc`): Japanese subtitles, REST API documented at `/api/openapi.json`. An account's API key is
//!   required (the key is the user's, typed in the settings; it is only ever sent to jimaku.cc). Entries are found by AniList id.
//! * **ajatt** (`subtitles.ajatt.top`): the static mirror of the kitsunekko collection, no key. Entries have no AniList id, so
//!   they are found by title (exact first, then containment) and the entry name is shown next to every file so a wrong season is visible.
//!
//! These are subtitle providers, not addons: nothing here knows about video sources.

use std::sync::Arc;

use immersion_platform::{HttpClient, HttpOptions};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::library::title_score;
use crate::store::Ctx;

pub const JIMAKU_ENDPOINT: &str = "https://jimaku.cc";
pub const AJATT_ENDPOINT: &str = "https://subtitles.ajatt.top";
const MAX_ENTRIES: usize = 3;
const INDEX_TTL_SECS: i64 = 7 * 24 * 3600;
const SUBTITLE_EXTENSIONS: [&str; 4] = ["srt", "ass", "ssa", "vtt"];
const USER_AGENT: &str = concat!("Immersion/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TitleNames {
    #[serde(default)]
    pub romaji: String,
    #[serde(default)]
    pub english: Option<String>,
    #[serde(default)]
    pub native: Option<String>,
}

impl TitleNames {
    fn all(&self) -> Vec<&str> {
        [Some(self.romaji.as_str()), self.english.as_deref(), self.native.as_deref()].into_iter().flatten().filter(|s| !s.trim().is_empty()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubtitleFile {
    pub provider: &'static str,
    /// The provider's entry (title) the file belongs to: shown so a wrong season is visible.
    pub entry: String,
    pub name: String,
    pub url: String,
    pub size: Option<u64>,
    /// `srt`, `ass`, `ssa` or `vtt`.
    pub format: String,
    pub episode: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderNote {
    pub provider: &'static str,
    /// `ok`, `needs_key`, `bad_key`, `rate_limited` or `error`.
    pub status: &'static str,
    pub message: Option<String>,
    pub count: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SubSearch {
    pub files: Vec<SubtitleFile>,
    pub notes: Vec<ProviderNote>,
}

#[derive(Clone)]
pub struct SubSources {
    ctx: Ctx,
    http: Arc<dyn HttpClient>,
    jimaku: String,
    ajatt: String,
}

impl SubSources {
    pub fn new(ctx: Ctx, http: Arc<dyn HttpClient>, jimaku: &str, ajatt: &str) -> Self {
        Self { ctx, http, jimaku: jimaku.trim_end_matches('/').to_string(), ajatt: ajatt.trim_end_matches('/').to_string() }
    }

    /// Host of Jimaku: the only place the user's key is ever sent.
    pub fn jimaku_host(&self) -> Option<String> {
        url::Url::parse(&self.jimaku).ok().and_then(|u| u.host_str().map(String::from))
    }

    /// Searches both providers for `episode` (`None` for a film). Each provider's outcome is reported on its own: one being down,
    /// rate-limited or lacking a key never hides the other's results.
    pub async fn search(&self, anilist_id: u32, names: &TitleNames, episode: Option<u32>, jimaku_key: Option<&str>) -> SubSearch {
        let j = self.search_jimaku(anilist_id, names, episode, jimaku_key).await;
        let a = self.search_ajatt(names, episode).await;
        let mut out = SubSearch::default();
        for (files, note) in [j, a] {
            out.files.extend(files);
            out.notes.push(note);
        }
        out
    }

    // ------------------------------------------------------------------ Jimaku

    async fn jimaku_get(&self, path_and_query: &str, key: &str) -> Result<Value, (&'static str, String)> {
        let opts = HttpOptions::default().timeout(10_000).max_bytes(1024 * 1024).header("Authorization", key).header("User-Agent", USER_AGENT);
        let resp = self.http.get(&format!("{}{path_and_query}", self.jimaku), &opts).await.map_err(|e| ("error", e.to_string()))?;
        match resp.status {
            200..=299 => serde_json::from_slice(&resp.body).map_err(|e| ("error", format!("unexpected answer: {e}"))),
            401 => Err(("bad_key", "Jimaku refused the API key".into())),
            429 => Err(("rate_limited", "Jimaku rate limit reached, try again in a moment".into())),
            s => Err(("error", format!("Jimaku answered HTTP {s}"))),
        }
    }

    async fn search_jimaku(&self, anilist_id: u32, names: &TitleNames, episode: Option<u32>, key: Option<&str>) -> (Vec<SubtitleFile>, ProviderNote) {
        let note = |status, message: Option<String>, count| ProviderNote { provider: "jimaku", status, message, count };
        let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) else {
            return (vec![], note("needs_key", Some("Add your Jimaku API key in the settings to search jimaku.cc".into()), 0));
        };
        match self.jimaku_files(anilist_id, names, episode, key).await {
            Ok(files) => {
                let n = files.len();
                (files, note("ok", None, n))
            }
            Err((status, msg)) => (vec![], note(status, Some(msg), 0)),
        }
    }

    async fn jimaku_files(&self, anilist_id: u32, names: &TitleNames, episode: Option<u32>, key: &str) -> Result<Vec<SubtitleFile>, (&'static str, String)> {
        let mut entries = entries_of(&self.jimaku_get(&format!("/api/entries/search?anilist_id={anilist_id}"), key).await?);
        if entries.is_empty() && !names.romaji.trim().is_empty() {
            // not indexed by AniList id: fuzzy search by title, keeping only entries whose names really match
            let q = url::form_urlencoded::byte_serialize(names.romaji.as_bytes()).collect::<String>();
            let found = entries_of(&self.jimaku_get(&format!("/api/entries/search?anime=true&query={q}"), key).await?);
            entries = found.into_iter().filter(|e| names.all().iter().any(|w| e.names().iter().any(|n| title_score(w, n) >= 0.99))).collect();
        }
        let mut out: Vec<SubtitleFile> = Vec::new();
        for e in entries.into_iter().take(MAX_ENTRIES) {
            let q = episode.map(|n| format!("?episode={n}")).unwrap_or_default();
            let files = self.jimaku_get(&format!("/api/entries/{}/files{q}", e.id), key).await?;
            for f in files.as_array().into_iter().flatten() {
                let (Some(name), Some(url)) = (f["name"].as_str(), f["url"].as_str()) else { continue };
                let Some(format) = subtitle_format(name) else { continue }; // archives and the like are not played
                let Some(url) = self.same_host(&self.jimaku, url) else { continue };
                out.push(SubtitleFile { provider: "jimaku", entry: e.name.clone(), name: name.to_string(), url, size: f["size"].as_u64(), format, episode: episode_of(name) });
            }
        }
        dedup(&mut out);
        Ok(out)
    }

    /// `candidate` (absolute or relative to `base`) if it stays on `base`'s host.
    fn same_host(&self, base: &str, candidate: &str) -> Option<String> {
        let base = url::Url::parse(&format!("{base}/")).ok()?;
        let u = base.join(candidate).ok()?;
        (matches!(u.scheme(), "http" | "https") && u.host_str() == base.host_str()).then(|| u.to_string())
    }

    // ------------------------------------------------------------------ ajatt mirror

    async fn search_ajatt(&self, names: &TitleNames, episode: Option<u32>) -> (Vec<SubtitleFile>, ProviderNote) {
        let note = |status, message: Option<String>, count| ProviderNote { provider: "ajatt", status, message, count };
        match self.ajatt_files(names, episode).await {
            Ok(files) => {
                let n = files.len();
                (files, note("ok", None, n))
            }
            Err(msg) => (vec![], note("error", Some(msg), 0)),
        }
    }

    async fn ajatt_index(&self) -> Result<Vec<IndexEntry>, String> {
        if let Ok(Some(doc)) = self.ctx.db.get("subsources", "ajatt:index").await {
            if doc["at"].as_i64().is_some_and(|at| self.ctx.now() - at < INDEX_TTL_SECS) {
                if let Ok(list) = serde_json::from_value::<Vec<IndexEntry>>(doc["entries"].clone()) {
                    return Ok(list);
                }
            }
        }
        let body = self.ajatt_page("index.html", 12 * 1024 * 1024).await?;
        let list = parse_index(&body);
        if list.is_empty() {
            return Err("the subtitle catalogue has an unexpected layout".into());
        }
        let _ = self.ctx.db.put("subsources", "ajatt:index", &json!({ "at": self.ctx.now(), "entries": list })).await;
        Ok(list)
    }

    async fn ajatt_page(&self, rel: &str, max: u64) -> Result<String, String> {
        let url = self.same_host(&self.ajatt, rel).ok_or("unexpected address")?;
        let resp = self.http.get(&url, &HttpOptions::default().timeout(30_000).max_bytes(max).header("User-Agent", USER_AGENT)).await.map_err(|e| e.to_string())?;
        if !resp.is_success() {
            return Err(format!("the subtitle catalogue answered HTTP {}", resp.status));
        }
        Ok(String::from_utf8_lossy(&resp.body).into_owned())
    }

    async fn ajatt_files(&self, names: &TitleNames, episode: Option<u32>) -> Result<Vec<SubtitleFile>, String> {
        let wanted = names.all();
        if wanted.is_empty() {
            return Ok(vec![]);
        }
        let index = self.ajatt_index().await?;
        let matches = rank_entries(&index, &wanted);
        let mut out = Vec::new();
        for e in matches.into_iter().take(MAX_ENTRIES) {
            let page = self.ajatt_page(&e.href, 2 * 1024 * 1024).await?;
            let is_movie = e.kind == "anime_movie";
            for f in parse_entry_files(&page) {
                let Some(url) = self.same_host("https://raw.githubusercontent.com", &f.url).or_else(|| self.same_host(&self.ajatt, &f.url)) else { continue };
                let Some(format) = subtitle_format(&f.name) else { continue };
                let ep = episode_of(&f.name);
                // a series is asked for one episode; a film's files carry no episode number
                if let Some(want) = episode {
                    if ep != Some(want) {
                        continue;
                    }
                } else if !is_movie && ep.is_some() && e.kind == "anime_tv" {
                    continue;
                }
                out.push(SubtitleFile { provider: "ajatt", entry: e.name.clone(), name: f.name, url, size: f.size, format, episode: ep });
            }
        }
        dedup(&mut out);
        Ok(out)
    }
}

// ---------------------------------------------------------------------- parsing helpers

struct JEntry {
    id: i64,
    name: String,
    japanese: Option<String>,
    english: Option<String>,
}
impl JEntry {
    fn names(&self) -> Vec<&str> {
        [Some(self.name.as_str()), self.japanese.as_deref(), self.english.as_deref()].into_iter().flatten().collect()
    }
}
fn entries_of(v: &Value) -> Vec<JEntry> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            Some(JEntry { id: e["id"].as_i64()?, name: e["name"].as_str()?.to_string(), japanese: e["japanese_name"].as_str().map(String::from), english: e["english_name"].as_str().map(String::from) })
        })
        .collect()
}

fn dedup(files: &mut Vec<SubtitleFile>) {
    let mut seen = std::collections::HashSet::new();
    files.retain(|f| seen.insert(f.url.clone()));
}

/// `srt` / `ass` / `ssa` / `vtt` from a file name (`None` for anything else: archives, images…).
pub fn subtitle_format(name: &str) -> Option<String> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    SUBTITLE_EXTENSIONS.contains(&ext.as_str()).then_some(ext)
}

/// Episode number guessed from a subtitle file name: `S01E06`, `E06`, `EP06`, ` - 06`, `第6話`, `#06`.
pub fn episode_of(name: &str) -> Option<u32> {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    // drop bracketed tags first: `[Group]`, `[1080p]`, `[ABCD1234]` must not look like episodes
    let s = Regex::new(r"\[[^\]]*\]|\([^)]*\)").unwrap().replace_all(stem, " ").to_string();
    for re in [r"(?i)\bS\d{1,2}\s*E(\d{1,4})\b", r"(?i)\bE(?:P|PISODE)?\s*(\d{1,4})\b", r"第\s*(\d{1,4})\s*話", r"#\s*(\d{1,4})\b", r"\s-\s(\d{1,4})(?:v\d)?(?:\s|$|\.)"] {
        if let Some(n) = Regex::new(re).unwrap().captures(&s).and_then(|c| c[1].parse().ok()) {
            return Some(n);
        }
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct IndexEntry {
    href: String,
    name: String,
    english: Option<String>,
    japanese: Option<String>,
    kind: String,
}

fn text_between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let j = s[i..].find(end)? + i;
    Some(&s[i..j])
}

fn unescape(s: &str) -> String {
    s.replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&").trim().to_string()
}

/// The catalogue page lists every entry: `<tr … data-entry-type="anime_tv"> … entry_name"><a href="…">Name</a> … english_name">…</td> … japanese_name">…</td>`.
fn parse_index(html: &str) -> Vec<IndexEntry> {
    html.split("<tr ")
        .filter(|row| row.contains("data-entry-type="))
        .filter_map(|row| {
            let kind = text_between(row, "data-entry-type=\"", "\"")?.to_string();
            let a = text_between(row, "class=\"entry_name\"><a href=\"", "</a>")?;
            let (href, name) = a.split_once("\">")?;
            let opt = |cls: &str| text_between(row, &format!("class=\"{cls}\">"), "</td>").map(unescape).filter(|t| !t.is_empty() && t != "None");
            Some(IndexEntry { href: unescape(href), name: unescape(name), english: opt("english_name"), japanese: opt("japanese_name"), kind })
        })
        .collect()
}

/// Entries matching `wanted` titles: exact (alphanumeric-normalised) matches if any, otherwise the best containment matches
/// (a title contained in a longer one: that can be another season, which is why the entry name stays visible in the UI).
fn rank_entries<'a>(index: &'a [IndexEntry], wanted: &[&str]) -> Vec<&'a IndexEntry> {
    let score = |e: &IndexEntry| -> f32 {
        let names = [Some(e.name.as_str()), e.english.as_deref(), e.japanese.as_deref()];
        wanted.iter().flat_map(|w| names.iter().flatten().map(move |n| title_score(w, n))).fold(0.0, f32::max)
    };
    let scored: Vec<(f32, &IndexEntry)> = index.iter().map(|e| (score(e), e)).collect();
    let exact: Vec<&IndexEntry> = scored.iter().filter(|(s, _)| *s >= 0.99).map(|(_, e)| *e).collect();
    if !exact.is_empty() {
        return exact;
    }
    let mut loose: Vec<(f32, &IndexEntry)> = scored.into_iter().filter(|(s, _)| *s >= 0.75).collect();
    loose.sort_by(|a, b| b.0.total_cmp(&a.0));
    loose.into_iter().map(|(_, e)| e).collect()
}

struct PageFile {
    url: String,
    name: String,
    size: Option<u64>,
}

/// An entry page: one `<tr data-file-size="…">` per file with `data-download-url="…" data-filename="…"`.
fn parse_entry_files(html: &str) -> Vec<PageFile> {
    html.split("<tr ")
        .filter(|row| row.contains("data-download-url="))
        .filter_map(|row| {
            Some(PageFile {
                url: unescape(text_between(row, "data-download-url=\"", "\"")?),
                name: unescape(text_between(row, "data-filename=\"", "\"")?),
                size: text_between(row, "data-file-size=\"", "\"").and_then(|s| s.parse().ok()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episodes_are_read_from_file_names() {
        for (name, ep) in [
            ("Hori-san to Miyamura-kun - E06 [Gemini Neon][Edited].ja.srt", Some(6)),
            ("Frieren S01E12.ja.srt", Some(12)),
            ("[Group] Title - 07 [1080p][ABCD1234].ass", Some(7)),
            ("Title EP03.srt", Some(3)),
            ("葬送のフリーレン 第5話.ass", Some(5)),
            ("Movie [1080p][A1B2C3D4].ja.srt", None),
            ("Title 1080p BD.srt", None),
        ] {
            assert_eq!(episode_of(name), ep, "{name}");
        }
    }

    #[test]
    fn only_subtitle_formats_are_kept() {
        assert_eq!(subtitle_format("a.JA.SRT").as_deref(), Some("srt"));
        assert_eq!(subtitle_format("a.ass").as_deref(), Some("ass"));
        assert_eq!(subtitle_format("a.zip"), None);
        assert_eq!(subtitle_format("noext"), None);
    }

    const INDEX: &str = r##"<table><tbody>
      <tr data-timestamp="1" data-entry-type="anime_tv"><td data-cell="#" class="entry_number">1</td>
        <td data-cell="Name" class="entry_name"><a href="anime_tv/hori.html">Hori-san to Miyamura-kun</a></td>
        <td class="entry_type">Anime TV</td><td data-cell="English" class="english_name">None</td>
        <td data-cell="Japanese" class="japanese_name">堀さんと宮村くん</td></tr>
      <tr data-timestamp="2" data-entry-type="anime_tv"><td class="entry_number">2</td>
        <td data-cell="Name" class="entry_name"><a href="anime_tv/tensei-3.html">Tensei Kizoku, Kantei Skill de Nariagaru 3rd Season</a></td>
        <td class="entry_type">Anime TV</td><td class="english_name">As a Reincarnated Aristocrat, I&#39;ll Use My Appraisal Skill</td><td class="japanese_name">転生貴族 第3期</td></tr>
      <tr data-timestamp="3" data-entry-type="anime_movie"><td class="entry_number">3</td>
        <td class="entry_name"><a href="anime_movie/kimi.html">Kimi no Na wa.</a></td><td class="entry_type">Movie</td>
        <td class="english_name">Your Name.</td><td class="japanese_name">君の名は。</td></tr></tbody></table>"##;

    #[test]
    fn the_catalogue_index_is_parsed() {
        let idx = parse_index(INDEX);
        assert_eq!(idx.len(), 3);
        assert_eq!((idx[0].href.as_str(), idx[0].name.as_str(), idx[0].english.as_deref(), idx[0].japanese.as_deref(), idx[0].kind.as_str()), ("anime_tv/hori.html", "Hori-san to Miyamura-kun", None, Some("堀さんと宮村くん"), "anime_tv"));
        assert_eq!(idx[1].english.as_deref(), Some("As a Reincarnated Aristocrat, I'll Use My Appraisal Skill"));
        assert_eq!(idx[2].kind, "anime_movie");
    }

    #[test]
    fn an_exact_title_wins_over_a_longer_one_that_merely_contains_it() {
        let idx = parse_index(INDEX);
        assert_eq!(rank_entries(&idx, &["Hori-san to Miyamura-kun"]).iter().map(|e| e.href.as_str()).collect::<Vec<_>>(), vec!["anime_tv/hori.html"]);
        assert_eq!(rank_entries(&idx, &["Nothing like it", "君の名は。"]).iter().map(|e| e.href.as_str()).collect::<Vec<_>>(), vec!["anime_movie/kimi.html"], "any of the three names can match");
        // no exact entry: the containing one is offered (the UI shows its name)
        assert_eq!(rank_entries(&idx, &["Tensei Kizoku, Kantei Skill de Nariagaru"]).len(), 1);
        assert!(rank_entries(&idx, &["Totally different"]).is_empty());
    }

    #[test]
    fn entry_pages_list_their_files() {
        let page = r#"<tr data-timestamp="9" data-file-size="21208"><td class="entry_name">
          <input type="checkbox" class="file-checkbox" data-download-url="https://raw.githubusercontent.com/x/y/E06%20%5BG%5D.ja.srt" data-filename="Hori - E06 [G].ja.srt">
          <a href="https://raw.githubusercontent.com/x/y/E06%20%5BG%5D.ja.srt">x</a></td></tr>
          <tr><td>no file here</td></tr>"#;
        let f = parse_entry_files(page);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].name.as_str(), f[0].size), ("Hori - E06 [G].ja.srt", Some(21208)));
        assert!(f[0].url.starts_with("https://raw.githubusercontent.com/"));
    }
}
