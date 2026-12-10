//! Local library: scan a folder chosen by the user, parse file names, match with AniList.

use std::path::Path;

use immersion_platform::id_key;
use serde_json::json;
use regex::Regex;
use serde::Serialize;

use crate::anilist::Catalog;
use crate::store::{Ctx, DbError};

pub const VIDEO_EXTENSIONS: [&str; 8] = ["mkv", "mp4", "webm", "avi", "mov", "m4v", "ts", "m2ts"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParsedName {
    pub title: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub year: Option<u32>,
    pub release_group: Option<String>,
}

/// Extracts what can be guessed from a file name (or the series folder name):
/// `[Group] Title - 05 [1080p].mkv`, `Title S02E07.mkv`, `Title.2019.1080p.mkv`…
pub fn parse_filename(file_name: &str) -> ParsedName {
    let stem = Path::new(file_name).file_stem().and_then(|s| s.to_str()).unwrap_or(file_name);
    let mut s = stem.to_string();

    let group = Regex::new(r"^\s*\[([^\]]+)\]").unwrap().captures(&s).map(|c| c[1].trim().to_string());
    // drop bracketed / parenthesised tags: [1080p] (BD) [A1B2C3D4]
    s = Regex::new(r"\[[^\]]*\]|\([^)]*\)").unwrap().replace_all(&s, " ").to_string();
    s = s.replace(['_', '.'], " ");

    let (mut season, mut episode) = (None, None);
    if let Some(c) = Regex::new(r"(?i)\bS(\d{1,2})\s*E(\d{1,3})\b").unwrap().captures(&s) {
        season = c[1].parse().ok();
        episode = c[2].parse().ok();
        s = s[..c.get(0).unwrap().start()].to_string();
    } else if let Some(c) = Regex::new(r"(?i)\s-\s(\d{1,3})(?:v\d)?(?:\s|$)").unwrap().captures(&s) {
        episode = c[1].parse().ok();
        s = s[..c.get(0).unwrap().start()].to_string();
    } else if let Some(c) = Regex::new(r"(?i)\b(?:ep|episode)\s*(\d{1,3})\b").unwrap().captures(&s) {
        episode = c[1].parse().ok();
        s = s[..c.get(0).unwrap().start()].to_string();
    }

    let mut year = None;
    if let Some(c) = Regex::new(r"\b(19[5-9]\d|20[0-4]\d)\b").unwrap().captures(&s) {
        year = c[1].parse().ok();
        s = s[..c.get(0).unwrap().start()].to_string();
    }
    // trailing technical words
    let tech = Regex::new(r"(?i)\b(1080p|720p|480p|2160p|4k|bluray|bdrip|web-?dl|webrip|hevc|x26[45]|aac|flac|10bit|dual audio)\b.*$").unwrap();
    s = tech.replace(&s, "").to_string();

    let title = s.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(|c: char| c == '-' || c == ' ').to_string();
    ParsedName { title, season, episode, year, release_group: group }
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryItem {
    pub path: String,
    pub title_guess: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub anilist_id: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScanReport {
    pub files_found: usize,
    pub matched: usize,
    pub unmatched: usize,
}

/// Is this path a video file we know how to list? (The directory walk itself lives in `immersion-native`.)
pub fn is_video(path: &str) -> bool {
    Path::new(path).extension().and_then(|x| x.to_str()).is_some_and(|x| VIDEO_EXTENSIONS.contains(&x.to_ascii_lowercase().as_str()))
}

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Title similarity used for matching (exact or containment on the alphanumeric form).
pub fn title_score(wanted: &str, candidate: &str) -> f32 {
    let (a, b) = (norm(wanted), norm(candidate));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    if short.len() >= 4 && long.contains(short.as_str()) {
        return 0.6 + 0.35 * short.len() as f32 / long.len() as f32;
    }
    0.0
}

pub struct Library {
    ctx: Ctx,
}

impl Library {
    pub fn new(ctx: Ctx) -> Self {
        Self { ctx }
    }

    pub async fn items(&self, profile_id: i64) -> Result<Vec<LibraryItem>, DbError> {
        let rows = self.ctx.db.list("library_items", &format!("{}:", id_key(profile_id))).await?;
        let mut items: Vec<LibraryItem> = rows
            .iter()
            .map(|(_, d)| LibraryItem {
                path: d["path"].as_str().unwrap_or("").into(),
                title_guess: d["title_guess"].as_str().unwrap_or("").into(),
                season: d["season"].as_u64().map(|v| v as u32),
                episode: d["episode"].as_u64().map(|v| v as u32),
                anilist_id: d["anilist_id"].as_u64().map(|v| v as u32),
            })
            .collect();
        items.sort_by(|a, b| (&a.title_guess, a.season, a.episode, &a.path).cmp(&(&b.title_guess, b.season, b.episode, &b.path)));
        Ok(items)
    }

    pub async fn is_empty(&self, profile_id: i64) -> Result<bool, DbError> {
        Ok(self.items(profile_id).await?.is_empty())
    }

    /// Stores the already-listed video `files` and matches series with AniList (one search per
    /// distinct title). Without network, files are still stored, unmatched.
    pub async fn scan_and_match(&self, profile_id: i64, files: &[String], catalog: &Catalog) -> Result<ScanReport, DbError> {
        let mut report = ScanReport { files_found: files.len(), ..Default::default() };
        let mut matches: std::collections::HashMap<String, Option<u32>> = std::collections::HashMap::new();

        for f in files {
            let path = Path::new(f);
            // series folder name is often better than the file name
            let mut parsed = parse_filename(&path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
            if parsed.title.is_empty() || parsed.title.chars().all(|c| c.is_ascii_digit()) {
                if let Some(parent) = path.parent().and_then(|p| p.file_name()) {
                    parsed.title = parse_filename(&parent.to_string_lossy()).title;
                }
            }
            let id = if let Some(v) = matches.get(&parsed.title.to_lowercase()) {
                *v
            } else {
                let found = match catalog.search(&parsed.title).await {
                    Ok(page) => page
                        .items
                        .iter()
                        .map(|m| {
                            let s = [&m.title_romaji, &m.title_english, &m.title_native].iter().map(|t| title_score(&parsed.title, t)).fold(0.0, f32::max);
                            (s, m.id)
                        })
                        .filter(|(s, _)| *s >= 0.6)
                        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
                        .map(|(_, id)| id),
                    Err(_) => None,
                };
                matches.insert(parsed.title.to_lowercase(), found);
                found
            };
            if id.is_some() {
                report.matched += 1;
            } else {
                report.unmatched += 1;
            }
            let doc = json!({ "path": f, "title_guess": parsed.title, "season": parsed.season, "episode": parsed.episode,
                              "anilist_id": id, "scanned_at": self.ctx.now() });
            self.ctx.db.put("library_items", &format!("{}:{f}", id_key(profile_id)), &doc).await?;
        }
        Ok(report)
    }
}
