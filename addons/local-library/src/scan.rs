//! Library scan: turns the video files of a folder into catalogue entries. Nothing is read from the network; only file names and
//! sidecar subtitle files are looked at.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use crate::config::Config;

const VIDEO_EXT: &[&str] = &["mp4", "m4v", "mkv", "webm", "mov", "avi", "ogv"];
const SUB_EXT: &[&str] = &["srt", "ass", "ssa", "vtt"];
const QUALITY: &[&str] = &[
    "480p", "576p", "720p", "1080p", "1440p", "2160p", "4k", "x264", "x265", "h264", "h265", "hevc", "av1", "bluray", "bdrip", "brrip",
    "webrip", "web-dl", "webdl", "dvdrip", "hdtv", "aac", "flac", "10bit", "8bit", "multi", "dual",
];

#[derive(Debug, Clone)]
pub struct SubFile {
    pub lang: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Item {
    /// `local:` + 16 hex digits of a stable hash of the path relative to the library root.
    pub id: String,
    pub path: PathBuf,
    pub title: String,
    pub year: Option<u32>,
    pub anilist: Option<i64>,
    pub size: u64,
    pub subs: Vec<SubFile>,
}

#[derive(Debug, Default, Clone)]
pub struct Library {
    pub items: Vec<Item>,
}

impl Library {
    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id || i.id.strip_prefix("local:") == Some(id))
    }
    pub fn by_anilist(&self, anilist: i64) -> Vec<&Item> {
        self.items.iter().filter(|i| i.anilist == Some(anilist)).collect()
    }
}

/// FNV-1a 64 bits: stable across Rust versions and platforms (unlike `DefaultHasher`).
pub fn stable_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn item_id(relative: &str) -> String {
    format!("local:{:016x}", stable_hash(&relative.replace('\\', "/")))
}

pub fn scan(cfg: &Config) -> Library {
    let mut items = Vec::new();
    for entry in WalkDir::new(&cfg.library_path).max_depth(cfg.max_depth).follow_links(false).sort_by_file_name().into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || !has_ext(entry.path(), VIDEO_EXT) {
            continue;
        }
        let rel = entry.path().strip_prefix(&cfg.library_path).unwrap_or(entry.path()).to_string_lossy().replace('\\', "/");
        let stem = entry.path().file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let (title, year, tag) = clean_title(&stem);
        let mapped = cfg.anilist.iter().find(|(_, f)| f.replace('\\', "/") == rel).and_then(|(id, _)| id.parse::<i64>().ok());
        items.push(Item {
            id: item_id(&rel),
            path: entry.path().to_path_buf(),
            title,
            year,
            anilist: mapped.or(tag),
            size: entry.metadata().map(|m| m.len()).unwrap_or(0),
            subs: find_subs(entry.path(), &stem),
        });
    }
    Library { items }
}

fn has_ext(p: &Path, list: &[&str]) -> bool {
    p.extension().map(|e| list.contains(&e.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
}

/// Sidecar subtitles: `<stem>.<lang>.<ext>` or `<stem>.<ext>` next to the video, or in a `subs/` sub-folder.
fn find_subs(video: &Path, stem: &str) -> Vec<SubFile> {
    let Some(dir) = video.parent() else { return Vec::new() };
    let mut out: BTreeMap<String, SubFile> = BTreeMap::new();
    for d in [dir.to_path_buf(), dir.join("subs")] {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && has_ext(p, SUB_EXT)).collect();
        files.sort();
        for p in files {
            let fname = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let Some(rest) = fname.strip_prefix(stem).and_then(|r| r.strip_prefix('.')) else { continue };
            let parts: Vec<&str> = rest.split('.').collect();
            let lang = if parts.len() >= 2 { normalize_lang(parts[parts.len() - 2]) } else { "und".to_string() };
            out.entry(format!("{lang}:{}", p.display())).or_insert(SubFile { lang, path: p });
        }
    }
    out.into_values().collect()
}

pub fn normalize_lang(s: &str) -> String {
    match s.to_lowercase().as_str() {
        "ja" | "jpn" | "jp" | "japanese" => "ja".into(),
        "en" | "eng" | "english" => "en".into(),
        "fr" | "fre" | "fra" | "french" => "fr".into(),
        x if (2..=3).contains(&x.len()) && x.chars().all(|c| c.is_ascii_alphabetic()) => x.to_string(),
        _ => "und".into(),
    }
}

/// File name → (display title, year, AniList id when the name carries `anilist-<id>`).
/// Removes `[group]` / `{tag}` / `(...)` blocks and everything from the first quality token on.
pub fn clean_title(stem: &str) -> (String, Option<u32>, Option<i64>) {
    let mut anilist = None;
    let mut year = None;
    let mut out = String::new();
    let mut depth = 0usize;
    let mut group = String::new();
    for c in stem.chars() {
        match c {
            '[' | '{' | '(' => {
                if depth == 0 {
                    group.clear();
                }
                depth += 1;
            }
            ']' | '}' | ')' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    if let Some(id) = anilist_tag(&group) {
                        anilist = Some(id);
                    } else if let Some(y) = as_year(group.trim()) {
                        year = Some(y);
                    }
                }
            }
            _ if depth > 0 => group.push(c),
            _ => out.push(c),
        }
    }
    if anilist.is_none() {
        anilist = anilist_tag(stem);
    }
    let spaced: String = out.chars().map(|c| if c == '.' || c == '_' { ' ' } else { c }).collect();
    let mut words = Vec::new();
    for w in spaced.split_whitespace() {
        let lw = w.to_lowercase();
        if QUALITY.contains(&lw.as_str()) {
            break;
        }
        if let Some(y) = as_year(w) {
            if !words.is_empty() {
                year = year.or(Some(y));
                break;
            }
        }
        words.push(w);
    }
    let title = words.join(" ").trim_matches(|c: char| c == '-' || c.is_whitespace()).to_string();
    (if title.is_empty() { stem.to_string() } else { title }, year, anilist)
}

fn as_year(s: &str) -> Option<u32> {
    (s.len() == 4 && s.chars().all(|c| c.is_ascii_digit())).then(|| s.parse().ok()).flatten().filter(|y| (1900..=2099).contains(y))
}

fn anilist_tag(s: &str) -> Option<i64> {
    let lower = s.to_lowercase();
    let i = lower.find("anilist")?;
    let rest = lower[i + 7..].trim_start_matches(['-', '_', ':', ' ']);
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}
