use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnimeSubDir {
    pub title: String,
    pub dir_param: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteSubFile {
    pub name: String,
    pub download_url: String,
}

#[derive(Serialize, Deserialize)]
struct CachedCatalog {
    fetched_epoch: u64,
    dirs: Vec<AnimeSubDir>,
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Charge l'index des animes japonais disponibles sur Kitsunekko (avec cache local 7 jours).
pub fn fetch_kitsunekko_index(cache_path: Option<&Path>) -> Result<Vec<AnimeSubDir>> {
    if let Some(cp) = cache_path
        && cp.exists()
        && let Ok(raw) = fs::read_to_string(cp)
        && let Ok(cached) = serde_json::from_str::<CachedCatalog>(&raw)
        && now_epoch().saturating_sub(cached.fetched_epoch) < 7 * 86_400
        && !cached.dirs.is_empty()
    {
        return Ok(cached.dirs);
    }

    let html: String = ureq::get("https://kitsunekko.net/dirlist.php?dir=subtitles%2Fjapanese%2F")
        .header("User-Agent", "Mirukana/1.0")
        .call()
        .context("Unable to reach kitsunekko.net")?
        .body_mut()
        .read_to_string()?;

    let mut dirs = parse_kitsunekko_dirs_html(&html);
    if dirs.is_empty() {
        bail!("Kitsunekko catalog is empty or unavailable");
    }

    dirs.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));

    if let Some(cp) = cache_path {
        if let Some(parent) = cp.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let payload = CachedCatalog {
            fetched_epoch: now_epoch(),
            dirs: dirs.clone(),
        };
        if let Ok(json) = serde_json::to_string(&payload) {
            let _ = fs::write(cp, json);
        }
    }

    Ok(dirs)
}

/// Liste les fichiers `.srt` / `.ass` / `.zip` disponibles dans un dossier anime Kitsunekko.
pub fn fetch_kitsunekko_files(dir_param: &str) -> Result<Vec<RemoteSubFile>> {
    let url = format!("https://kitsunekko.net/dirlist.php?dir={dir_param}");
    let html: String = ureq::get(&url)
        .header("User-Agent", "Mirukana/1.0")
        .call()
        .context("Failed to list folder on kitsunekko.net")?
        .body_mut()
        .read_to_string()?;

    Ok(parse_kitsunekko_files_html(&html))
}

/// Recherche optionnelle via l'API Jimaku.cc si l'utilisateur renseigne sa clé API gratuite.
pub fn search_jimaku(api_key: &str, query: &str) -> Result<Vec<RemoteSubFile>> {
    let key = api_key.trim();
    if key.is_empty() {
        bail!("Missing Jimaku API key");
    }
    let encoded_q = url_encode_component(query.trim());
    let search_url = format!("https://jimaku.cc/api/entries/search?query={encoded_q}");

    let entries: Vec<serde_json::Value> = ureq::get(&search_url)
        .header("Authorization", key)
        .header("User-Agent", "Mirukana/1.0")
        .call()
        .context("Jimaku API request failed")?
        .body_mut()
        .read_json()?;

    let mut results = Vec::new();
    for entry in entries.iter().take(4) {
        let Some(id) = entry.get("id").and_then(|v| v.as_u64()) else {
            continue;
        };
        let files_url = format!("https://jimaku.cc/api/entries/{id}/files");
        let Ok(mut resp) = ureq::get(&files_url)
            .header("Authorization", key)
            .header("User-Agent", "Mirukana/1.0")
            .call()
        else {
            continue;
        };
        if let Ok(files) = resp.body_mut().read_json::<Vec<serde_json::Value>>() {
            for f in files {
                if let (Some(name), Some(dl)) = (
                    f.get("name").and_then(|v| v.as_str()),
                    f.get("url").and_then(|v| v.as_str()),
                ) {
                    results.push(RemoteSubFile {
                        name: name.to_string(),
                        download_url: dl.to_string(),
                    });
                }
            }
        }
    }
    Ok(results)
}

/// Télécharge un sous-titre (ou une archive `.zip`/`.7z`/`.rar`) et extrait les `.srt`/`.ass`
/// dans `dest_dir`. Retourne la liste des fichiers sous-titres extraits.
pub fn download_and_extract_subs(
    url: &str,
    file_name: &str,
    dest_dir: &Path,
) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(dest_dir)?;

    let resp = ureq::get(url)
        .header("User-Agent", "Mirukana/1.0")
        .call()
        .with_context(|| format!("Download failed: {url}"))?;

    let mut bytes = Vec::new();
    resp.into_body()
        .into_reader()
        .read_to_end(&mut bytes)?;

    if bytes.is_empty() {
        bail!("Downloaded file is empty");
    }

    let lower = file_name.to_ascii_lowercase();
    let mut extracted = Vec::new();

    if lower.ends_with(".zip") {
        let cursor = Cursor::new(bytes);
        let mut archive = ZipArchive::new(cursor).context("Invalid ZIP archive")?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            let Some(rel_name) = entry.enclosed_name().and_then(|p| p.file_name().map(|n| n.to_os_string())) else {
                continue;
            };
            let fname = rel_name.to_string_lossy().to_string();
            if is_sub_ext(&fname) {
                let target = dest_dir.join(&fname);
                let mut out_file = File::create(&target)?;
                std::io::copy(&mut entry, &mut out_file)?;
                extracted.push(target);
            }
        }
    } else if lower.ends_with(".7z") || lower.ends_with(".rar") {
        let stamp = now_epoch();
        let tmp_dir = std::env::temp_dir().join(format!("mirukana_sub_arch_{stamp}"));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir)?;
        let tmp_arch = tmp_dir.join(sanitize_filename(file_name));
        fs::write(&tmp_arch, &bytes)?;

        let out = Command::new("tar")
            .args([
                "-xf",
                &tmp_arch.to_string_lossy(),
                "-C",
                &tmp_dir.to_string_lossy(),
            ])
            .output();

        if let Ok(o) = out
            && o.status.success()
        {
            collect_sub_files_rec(&tmp_dir, dest_dir, &mut extracted);
        }
        let _ = fs::remove_dir_all(&tmp_dir);
        if extracted.is_empty() {
            bail!(
                "Archive {file_name} non supportée automatiquement ; télécharge un .srt/.ass/.zip."
            );
        }
    } else {
        let safe_name = sanitize_filename(file_name);
        let target = dest_dir.join(safe_name);
        fs::write(&target, &bytes)?;
        extracted.push(target);
    }

    extracted.sort();
    Ok(extracted)
}

fn collect_sub_files_rec(dir: &Path, dest_dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_sub_files_rec(&p, dest_dir, out);
        } else if let Some(fname) = p.file_name().and_then(|n| n.to_str())
            && is_sub_ext(fname)
        {
            let target = dest_dir.join(fname);
            if fs::copy(&p, &target).is_ok() {
                out.push(target);
            }
        }
    }
}

fn is_sub_ext(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".srt") || l.ends_with(".ass") || l.ends_with(".ssa") || l.ends_with(".vtt")
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect()
}

fn parse_kitsunekko_dirs_html(html: &str) -> Vec<AnimeSubDir> {
    let mut dirs = Vec::new();
    let needle = "href=\"/dirlist.php?dir=";
    let mut rest = html;

    while let Some(pos) = rest.find(needle) {
        let after_href = &rest[pos + needle.len()..];
        let Some(end_quote) = after_href.find('"') else {
            break;
        };
        let dir_param = &after_href[..end_quote];
        let after_quote = &after_href[end_quote + 1..];
        let Some(gt) = after_quote.find('>') else {
            break;
        };
        let after_tag = &after_quote[gt + 1..];
        let Some(close_a) = after_tag.find("</a>") else {
            break;
        };
        let inner = &after_tag[..close_a];
        rest = &after_tag[close_a + 4..];

        if dir_param == "subtitles%2Fjapanese%2F" || !dir_param.starts_with("subtitles%2Fjapanese%2F")
        {
            continue;
        }
        let title = strip_html_tags(inner).trim().to_string();
        if !title.is_empty() && title != "Japanese subtitles" {
            dirs.push(AnimeSubDir {
                title: decode_html_entities(&title),
                dir_param: dir_param.to_string(),
            });
        }
    }
    dirs
}

fn parse_kitsunekko_files_html(html: &str) -> Vec<RemoteSubFile> {
    let mut files = Vec::new();
    let needle = "href=\"subtitles/japanese/";
    let mut rest = html;

    while let Some(pos) = rest.find(needle) {
        let after_href = &rest[pos + 6..]; // garde "subtitles/japanese/..."
        let Some(end_quote) = after_href.find('"') else {
            break;
        };
        let raw_rel = &after_href[..end_quote];
        let after_quote = &after_href[end_quote + 1..];
        let Some(gt) = after_quote.find('>') else {
            break;
        };
        let after_tag = &after_quote[gt + 1..];
        let Some(close_a) = after_tag.find("</a>") else {
            break;
        };
        let inner = &after_tag[..close_a];
        rest = &after_tag[close_a + 4..];

        let name = decode_html_entities(strip_html_tags(inner).trim());
        let encoded_rel = raw_rel.replace(' ', "%20");
        let download_url = format!("https://kitsunekko.net/{encoded_rel}");
        if !name.is_empty() {
            files.push(RemoteSubFile { name, download_url });
        }
    }
    files
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '>' if in_tag => in_tag = false,
            '<' => in_tag = true,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// Keep unused Duration import avoided if not needed
const _: Duration = Duration::from_secs(0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_kitsunekko_html() {
        let dir_html = r#"
            <a href="/dirlist.php?dir=subtitles%2Fjapanese%2F">Japanese subtitles</a>
            <a href="/dirlist.php?dir=subtitles%2Fjapanese%2FSerial_Experiments_Lain%2F" class=""><strong>Serial Experiments Lain</strong> </a>
        "#;
        let dirs = parse_kitsunekko_dirs_html(dir_html);
        assert_eq!(dirs.len(), 1);
        assert_eq!(dirs[0].title, "Serial Experiments Lain");

        let files_html = r#"
            <a href="subtitles/japanese/Serial Experiments Lain/lain 01.srt"><strong>lain 01.srt</strong></a>
        "#;
        let files = parse_kitsunekko_files_html(files_html);
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].download_url,
            "https://kitsunekko.net/subtitles/japanese/Serial%20Experiments%20Lain/lain%2001.srt"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Automatic subtitle lookup (used by the torrent-streaming flow: no manual search needed)
//   1. Jimaku by AniList id (needs the free API key)       – best for recent / airing anime
//   2. AJATT Kitsunekko mirror (subtitles.ajatt.top)       – actively maintained, no key
//   3. Legacy kitsunekko.net                               – last resort
// ---------------------------------------------------------------------------------------------

/// What we are looking subtitles for.
#[derive(Debug, Clone, Default)]
pub struct SubQuery {
    pub anilist_id: Option<u32>,
    /// Every known title: romaji, English, native (Japanese), synonyms.
    pub titles: Vec<String>,
    pub episode: u32,
    /// Name of the video release being played (torrent title): subtitles made for the same kind
    /// of release (WEB / TV / Blu-ray) are timed alike, so they are preferred.
    pub release_hint: String,
}

/// A subtitle that was found, and where it came from.
#[derive(Debug, Clone)]
pub struct FoundSub {
    pub path: PathBuf,
    pub source: &'static str,
}

fn norm_tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() > 1 || t.chars().any(|c| !c.is_ascii()))
        .map(String::from)
        .collect()
}

fn norm_compact(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Similarity (0..1) between a wanted title and a catalog title: exact / containment on the
/// compact form (works for Japanese), otherwise token overlap.
pub fn title_similarity(wanted: &str, candidate: &str) -> f32 {
    let (a, b) = (norm_compact(wanted), norm_compact(candidate));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let (short, long) = if a.chars().count() <= b.chars().count() { (&a, &b) } else { (&b, &a) };
    if short.chars().count() >= 5 && long.contains(short.as_str()) {
        let ratio = short.chars().count() as f32 / long.chars().count() as f32;
        // "Show" inside "Show 2nd Season" must not beat the exact entry, but still qualifies.
        return 0.6 + 0.35 * ratio;
    }
    let (w, c) = (norm_tokens(wanted), norm_tokens(candidate));
    if w.is_empty() || c.is_empty() {
        return 0.0;
    }
    let common = w.iter().filter(|t| c.contains(t)).count() as f32;
    common / (w.len().max(c.len()) as f32)
}

/// Does a subtitle file name refer to episode `ep`? (`S01E05`, `E05`, `- 05`, `_05.`, …)
pub fn file_matches_episode(name: &str, ep: u32) -> bool {
    let lower = name.to_lowercase();
    let b = lower.as_bytes();

    // `S01E05` / `s1e5` → only the episode part counts (never the season).
    let mut i = 0;
    while i < b.len() {
        if b[i] == b's' && i + 1 < b.len() && b[i + 1].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j < b.len() && b[j] == b'e' && j + 1 < b.len() && b[j + 1].is_ascii_digit() {
                let mut k = j + 1;
                while k < b.len() && b[k].is_ascii_digit() {
                    k += 1;
                }
                return lower[j + 1..k].parse::<u32>().ok() == Some(ep);
            }
        }
        i += 1;
    }

    let mut tokens: Vec<(String, u32)> = Vec::new();
    let mut cur = String::new();
    let mut prev_alpha = String::new();
    for ch in lower.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else {
            if !cur.is_empty() {
                let n: u32 = cur.parse().unwrap_or(0);
                // ignore resolutions / codecs / years
                if !matches!(n, 264 | 265 | 480 | 720 | 1080 | 2160) && n < 1900 {
                    tokens.push((prev_alpha.clone(), n));
                }
                cur.clear();
            }
            if ch.is_alphabetic() {
                prev_alpha.push(ch);
                if prev_alpha.chars().count() > 3 {
                    prev_alpha.remove(0);
                }
            } else {
                prev_alpha.clear();
            }
        }
    }
    tokens
        .iter()
        .any(|(pre, n)| *n == ep && !matches!(pre.as_str(), "x" | "p" | "bit" | "v" | "mkv" | "s" | "ss" | "season"))
}

/// 0 = unknown, 1 = web, 2 = tv, 3 = blu-ray.
fn release_class(name: &str) -> u8 {
    let n = name.to_lowercase();
    let has = |ks: &[&str]| ks.iter().any(|k| n.contains(k));
    if has(&["bluray", "blu-ray", "bdrip", "bdmv", "remux", "[bd", "(bd", " bd "]) {
        3
    } else if has(&["netflix", "amzn", "web-dl", "webrip", "web ", "[web", "(web", ".web.", "crunchyroll", "funimation", "disney"]) {
        1
    } else if has(&["at-x", "atx", "bs11", "bs-11", "tokyo mx", "tbs", "hdtv", "mpeg2", " tv ", "[tv", "(tv", "raws"]) {
        2
    } else {
        0
    }
}

fn pick_episode<T, F: Fn(&T) -> &str>(items: &[T], ep: u32, hint: &str, name_of: F) -> Option<usize> {
    let want = release_class(hint);
    let mut hits: Vec<usize> = (0..items.len())
        .filter(|&i| {
            let n = name_of(&items[i]).to_lowercase();
            is_sub_ext(&n) || n.ends_with(".zip") || n.ends_with(".7z") || n.ends_with(".rar")
        })
        .filter(|&i| file_matches_episode(name_of(&items[i]), ep))
        .collect();
    // plain subtitle files before archives; clearly-Japanese names first; .srt before .ass
    hits.sort_by_key(|&i| {
        let n = name_of(&items[i]).to_lowercase();
        let class = release_class(&n);
        // same kind of release first, mismatching kind last (timing differs between WEB / TV / BD)
        let class_rank = if want == 0 || class == 0 { 1 } else if class == want { 0 } else { 2 };
        (!is_sub_ext(&n), jp_rank(&n), class_rank, !n.ends_with(".srt"))
    });
    hits.first().copied()
}

/// 0 = looks Japanese, 1 = unknown, 2 = looks like another language.
fn jp_rank(lower_name: &str) -> u8 {
    let has_jp_chars = lower_name
        .chars()
        .any(|c| ('\u{3040}'..='\u{30ff}').contains(&c) || ('\u{4e00}'..='\u{9fff}').contains(&c));
    if has_jp_chars
        || [".ja.", ".ja[", "[ja]", ".jp.", ".jpn.", "japanese", "netflix", "[cc]"]
            .iter()
            .any(|m| lower_name.contains(m))
    {
        0
    } else if [".en.", ".eng.", "english", ".fr.", ".es."].iter().any(|m| lower_name.contains(m)) {
        2
    } else {
        1
    }
}

fn download_episode(file: &RemoteSubFile, ep: u32, hint: &str, dest_dir: &Path) -> Result<PathBuf> {
    let mut got = download_and_extract_subs(&file.download_url, &file.name, dest_dir)?;
    let j = pick_episode(&got, ep, hint, |p| p.to_str().unwrap_or(""))
        .or(if got.len() == 1 { Some(0) } else { None })
        .context("Episode not found inside the subtitle archive")?;
    Ok(got.swap_remove(j))
}

// ---- Jimaku (by AniList id) -----------------------------------------------------------------

/// Files of a Jimaku entry matching the AniList id, filtered to the episode when possible.
pub fn jimaku_files_by_anilist(api_key: &str, anilist_id: u32, episode: u32) -> Result<Vec<RemoteSubFile>> {
    let key = api_key.trim();
    if key.is_empty() {
        bail!("no Jimaku API key set");
    }
    let entries: Vec<serde_json::Value> = ureq::get(&format!(
        "https://jimaku.cc/api/entries/search?anilist_id={anilist_id}"
    ))
    .header("Authorization", key)
    .header("User-Agent", "Mirukana/3.0")
    .call()
    .context("Jimaku request failed (bad API key?)")?
    .body_mut()
    .read_json()?;

    let Some(id) = entries.first().and_then(|e| e.get("id")).and_then(|v| v.as_u64()) else {
        bail!("anime not on Jimaku yet");
    };

    let fetch = |url: String| -> Result<Vec<RemoteSubFile>> {
        let files: Vec<serde_json::Value> = ureq::get(&url)
            .header("Authorization", key)
            .header("User-Agent", "Mirukana/3.0")
            .call()?
            .body_mut()
            .read_json()?;
        Ok(files
            .iter()
            .filter_map(|f| {
                Some(RemoteSubFile {
                    name: f.get("name")?.as_str()?.to_string(),
                    download_url: f.get("url")?.as_str()?.to_string(),
                })
            })
            .collect())
    };

    let filtered = fetch(format!("https://jimaku.cc/api/entries/{id}/files?episode={episode}")).unwrap_or_default();
    if !filtered.is_empty() {
        return Ok(filtered);
    }
    fetch(format!("https://jimaku.cc/api/entries/{id}/files"))
}

// ---- AJATT Kitsunekko mirror ----------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AjattEntry {
    pub name: String,
    pub english: String,
    pub japanese: String,
    /// Relative page, e.g. `anime_tv/seitokai-ni-mo-ana-wa-aru!.html`
    pub href: String,
}

const AJATT_BASE: &str = "https://subtitles.ajatt.top/";

#[derive(Serialize, Deserialize)]
struct CachedAjatt {
    fetched_epoch: u64,
    entries: Vec<AjattEntry>,
}

fn cell<'a>(row: &'a str, class: &str) -> &'a str {
    let marker = format!("class=\"{class}\">");
    let Some(p) = row.find(&marker) else { return "" };
    let rest = &row[p + marker.len()..];
    rest.split("</td>").next().unwrap_or("")
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_html_entities(out.trim())
}

pub fn parse_ajatt_index(html: &str) -> Vec<AjattEntry> {
    let mut out = Vec::new();
    for row in html.split("<tr data-timestamp=").skip(1) {
        let row = row.split("</tr>").next().unwrap_or(row);
        let name_cell = cell(row, "entry_name");
        let Some(hp) = name_cell.find("href=\"") else { continue };
        let href_rest = &name_cell[hp + 6..];
        let Some(he) = href_rest.find('"') else { continue };
        let none_to_empty = |s: String| if s == "None" { String::new() } else { s };
        out.push(AjattEntry {
            href: decode_html_entities(&href_rest[..he]),
            name: strip_tags(name_cell),
            english: none_to_empty(strip_tags(cell(row, "english_name"))),
            japanese: none_to_empty(strip_tags(cell(row, "japanese_name"))),
        });
    }
    out
}

pub fn fetch_ajatt_index(cache_path: Option<&Path>) -> Result<Vec<AjattEntry>> {
    if let Some(cp) = cache_path
        && let Ok(raw) = fs::read_to_string(cp)
        && let Ok(c) = serde_json::from_str::<CachedAjatt>(&raw)
        && now_epoch().saturating_sub(c.fetched_epoch) < 6 * 3600
        && !c.entries.is_empty()
    {
        return Ok(c.entries);
    }
    let html = ureq::get(&format!("{AJATT_BASE}index.html"))
        .header("User-Agent", "Mirukana/3.0")
        .call()
        .context("Unable to reach subtitles.ajatt.top")?
        .body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_to_string()?;
    let entries = parse_ajatt_index(&html);
    if entries.is_empty() {
        bail!("AJATT subtitle index is empty or its layout changed");
    }
    if let Some(cp) = cache_path {
        if let Some(parent) = cp.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(&CachedAjatt { fetched_epoch: now_epoch(), entries: entries.clone() }) {
            let _ = fs::write(cp, json);
        }
    }
    Ok(entries)
}

/// Files listed on an AJATT entry page (`data-download-url` + `download="name"`).
pub fn parse_ajatt_files(html: &str) -> Vec<RemoteSubFile> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(p) = rest.find("data-download-url=\"") {
        let after = &rest[p + 19..];
        let Some(e) = after.find('"') else { break };
        let url = decode_html_entities(&after[..e]);
        let tail = &after[e..];
        let name = tail
            .find("data-filename=\"")
            .map(|n| &tail[n + 15..])
            .and_then(|t| t.split('"').next())
            .map(decode_html_entities)
            .unwrap_or_else(|| {
                url.rsplit('/').next().map(percent_decode).unwrap_or_default()
            });
        out.push(RemoteSubFile { name, download_url: url });
        rest = tail;
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn find_in_ajatt(q: &SubQuery, cache: Option<&Path>, dest_dir: &Path) -> Result<PathBuf> {
    let index = fetch_ajatt_index(cache)?;
    let mut best: Option<(f32, &AjattEntry)> = None;
    for e in &index {
        let s = q
            .titles
            .iter()
            .flat_map(|t| [&e.name, &e.english, &e.japanese].into_iter().map(move |c| title_similarity(t, c)))
            .fold(0.0f32, f32::max);
        if best.is_none_or(|(b, _)| s > b) {
            best = Some((s, e));
        }
    }
    let Some((score, entry)) = best.filter(|(s, _)| *s >= 0.6) else {
        bail!("no matching anime in the AJATT index");
    };
    log::info!("AJATT match {:.2}: {}", score, entry.name);

    let page = ureq::get(&format!("{AJATT_BASE}{}", entry.href.replace(' ', "%20")))
        .header("User-Agent", "Mirukana/3.0")
        .call()
        .context("AJATT entry page unavailable")?
        .body_mut()
        .read_to_string()?;
    let files = parse_ajatt_files(&page);
    let Some(i) = pick_episode(&files, q.episode, &q.release_hint, |f| f.name.as_str()) else {
        bail!("“{}” found, but no file for episode {}", entry.name, q.episode);
    };
    download_episode(&files[i], q.episode, &q.release_hint, dest_dir)
}

/// Finds and downloads the Japanese subtitle of an episode without any user interaction.
/// On failure the error lists what every source answered (shown to the user).
pub fn auto_find_japanese_sub(
    q: &SubQuery,
    jimaku_key: &str,
    cache_dir: Option<&Path>,
    dest_dir: &Path,
) -> Result<FoundSub> {
    if q.titles.iter().all(|t| t.trim().is_empty()) && q.anilist_id.is_none() {
        bail!("nothing to search for");
    }
    let mut report: Vec<String> = Vec::new();

    // 1. Jimaku by AniList id
    match q.anilist_id {
        Some(id) => match jimaku_files_by_anilist(jimaku_key, id, q.episode) {
            Ok(files) => match pick_episode(&files, q.episode, &q.release_hint, |f| f.name.as_str()) {
                Some(i) => match download_episode(&files[i], q.episode, &q.release_hint, dest_dir) {
                    Ok(path) => return Ok(FoundSub { path, source: "Jimaku" }),
                    Err(e) => report.push(format!("Jimaku: {e}")),
                },
                None => report.push(format!("Jimaku: no file for episode {}", q.episode)),
            },
            Err(e) => report.push(format!("Jimaku: {e}")),
        },
        None => report.push("Jimaku: unknown AniList id".into()),
    }

    // 2. AJATT mirror of Kitsunekko
    let ajatt_cache = cache_dir.map(|d| d.join("ajatt_index.json"));
    match find_in_ajatt(q, ajatt_cache.as_deref(), dest_dir) {
        Ok(path) => return Ok(FoundSub { path, source: "AJATT Kitsunekko" }),
        Err(e) => report.push(format!("AJATT: {e}")),
    }

    // 3. Legacy kitsunekko.net
    let legacy = (|| -> Result<PathBuf> {
        let index = fetch_kitsunekko_index(cache_dir.map(|d| d.join("kitsunekko_index.json")).as_deref())?;
        let mut best: Option<(f32, &AnimeSubDir)> = None;
        for dir in &index {
            let s = q.titles.iter().map(|t| title_similarity(t, &dir.title)).fold(0.0f32, f32::max);
            if best.is_none_or(|(b, _)| s > b) {
                best = Some((s, dir));
            }
        }
        let (_, dir) = best.filter(|(s, _)| *s >= 0.6).context("no matching anime")?;
        let files = fetch_kitsunekko_files(&dir.dir_param)?;
        let i = pick_episode(&files, q.episode, &q.release_hint, |f| f.name.as_str()).context("no file for this episode")?;
        download_episode(&files[i], q.episode, &q.release_hint, dest_dir)
    })();
    match legacy {
        Ok(path) => return Ok(FoundSub { path, source: "Kitsunekko" }),
        Err(e) => report.push(format!("Kitsunekko: {e}")),
    }

    bail!("{}", report.join(" · "))
}

#[cfg(test)]
mod auto_tests {
    use super::*;

    #[test]
    fn episode_file_matching() {
        assert!(file_matches_episode("[Group] Show - 05 [1080p].ja.srt", 5));
        assert!(file_matches_episode("Show.S01E05.WEB.ja.ass", 5));
        assert!(!file_matches_episode("Show - 15 [1080p].srt", 5));
        assert!(!file_matches_episode("Show 1080p x264.srt", 1));
        // the season number must never be taken for the episode
        assert!(!file_matches_episode("生徒会にも穴はある!.S01E07.WEBRip.Netflix.ja[cc].srt", 1));
        assert!(file_matches_episode("生徒会にも穴はある!.S01E07.WEBRip.Netflix.ja[cc].srt", 7));
    }

    #[test]
    fn title_overlap() {
        assert!(title_similarity("Sousou no Frieren", "Sousou no Frieren") > 0.9);
        assert!(title_similarity("Sousou no Frieren", "One Piece") < 0.2);
        assert!(title_similarity("生徒会にも穴はある！", "生徒会にも穴はある!") > 0.9);
        assert!(title_similarity("Show", "Show 2nd Season") < title_similarity("Show", "Show"));
    }

    #[test]
    fn parses_ajatt_pages() {
        let idx = r##"<tr data-timestamp="1" data-entry-type="anime_tv">
<td data-cell="#" class="entry_number"><span>41</span></td>
<td data-cell="Name" class="entry_name"><a href="anime_tv/seitokai-ni-mo-ana-wa-aru!.html">Seitokai ni mo Ana wa Aru!</a></td>
<td data-cell="English" class="english_name">Even the Student Council Has Its Holes!</td>
<td data-cell="Japanese" class="japanese_name">生徒会にも穴はある！</td></tr>
<tr data-timestamp="2"><td data-cell="Name" class="entry_name"><a href="anime_tv/x.html">X</a></td>
<td class="english_name">None</td><td class="japanese_name">None</td></tr>"##;
        let e = parse_ajatt_index(idx);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].japanese, "生徒会にも穴はある！");
        assert_eq!(e[1].english, "");

        let page = r#"<input type="checkbox" class="file-checkbox" data-download-url="https://raw.githubusercontent.com/x/Show%20A/ep.S01E07.ja.srt" data-filename="ep.S01E07.ja.srt">"#;
        let f = parse_ajatt_files(page);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].name, "ep.S01E07.ja.srt");
    }

    #[test]
    fn prefers_subtitles_made_for_the_same_kind_of_release() {
        let files = vec![
            "Show.S01E05.BluRay.ja.srt".to_string(),
            "Show.S01E05.WEBRip.Netflix.ja.srt".to_string(),
            "Show.S01E05.AT-X.ja.srt".to_string(),
        ];
        let by = |hint: &str| pick_episode(&files, 5, hint, |s| s.as_str()).unwrap();
        assert_eq!(by("[Erai-raws] Show - 05 [1080p][WEB]"), 1);
        assert_eq!(by("[NanakoRaws] Show - 05 (AT-X TV 1080p)"), 2);
        assert_eq!(by("[Judas] Show - 05 [BD 1080p]"), 0);
    }
}
