//! A source addon for the immersion player (protocol v1, `docs/addon-protocol.md`).
//!
//! For `anilist:<id>[:<episode>]` it asks AniList for the titles, searches nyaa.si's RSS feed for that episode and answers
//! with hash sources. **Raw releases** (category "Anime - Raw", or "raw" in the name) come first: the picture has no
//! burned-in subtitles, so the Japanese ones (Jimaku / the subtitle mirror, from the player) are the ones on screen.
//!
//! Only whole-episode releases are returned: a batch (`01-12`, `Season 1`, `BD Box`) cannot be mapped to one file without
//! reading its contents, and "the largest file" would be the wrong episode.
//!
//! This is its own program. It is not part of the application and the application does not know it exists.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use addon_protocol::{Manifest, Stream};
use addon_sdk::Addon;
use regex::Regex;

pub const NYAA: &str = "https://nyaa.si";
pub const ANILIST: &str = "https://graphql.anilist.co";

/// Public trackers handed to the player along with the hash (nyaa.si's own announce list).
const TRACKERS: [&str; 5] = [
    "http://nyaa.tracker.wf:7777/announce",
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://tracker.torrent.eu.org:451/announce",
];

#[derive(Clone)]
pub struct Config {
    pub nyaa: String,
    pub anilist: String,
}

impl Default for Config {
    fn default() -> Self {
        Config { nyaa: NYAA.into(), anilist: ANILIST.into() }
    }
}

pub struct Nyaa {
    cfg: Config,
    http: reqwest::Client,
    cache: Mutex<HashMap<String, (Instant, Vec<Stream>)>>,
}

/// One `<item>` of the RSS feed.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub title: String,
    pub seeders: u32,
    pub info_hash: String,
    pub category_id: String,
    pub size: Option<u64>,
    pub published: Option<String>,
}

impl Nyaa {
    pub fn new(cfg: Config) -> Self {
        let http = reqwest::Client::builder()
            .user_agent("immersion-nyaa-addon/0.1 (+local addon)")
            .timeout(Duration::from_secs(6))
            .build()
            .expect("http client");
        Nyaa { cfg, http, cache: Mutex::new(HashMap::new()) }
    }

    /// Titles AniList knows the anime by (romaji, English, native, a few synonyms), best first, without duplicates.
    async fn titles(&self, anilist_id: u32) -> Vec<String> {
        let q = "query($id:Int){Media(id:$id,type:ANIME){title{romaji english native} synonyms}}";
        let body = serde_json::json!({ "query": q, "variables": { "id": anilist_id } });
        let Ok(r) = self.http.post(&self.cfg.anilist).json(&body).send().await else { return Vec::new() };
        let Ok(v) = r.json::<serde_json::Value>().await else { return Vec::new() };
        let m = &v["data"]["Media"];
        let mut out: Vec<String> = Vec::new();
        for k in ["romaji", "english"] {
            if let Some(t) = m["title"][k].as_str() {
                out.push(t.to_string());
            }
        }
        // Latin synonyms only (release names are Latin); the native title is kept last for the rare release that uses it.
        for s in m["synonyms"].as_array().into_iter().flatten().filter_map(|s| s.as_str()).filter(|s| s.is_ascii()).take(2) {
            out.push(s.to_string());
        }
        if let Some(t) = m["title"]["native"].as_str() {
            out.push(t.to_string());
        }
        let mut seen = Vec::<String>::new();
        out.retain(|t| {
            let k = t.to_lowercase();
            !t.trim().is_empty() && !seen.contains(&k) && {
                seen.push(k);
                true
            }
        });
        out
    }

    async fn feed(&self, query: &str, category: &str) -> Vec<Item> {
        let url = format!("{}/?page=rss&f=0&c={}&q={}", self.cfg.nyaa.trim_end_matches('/'), category, urlencoding::encode(query));
        let Ok(r) = self.http.get(&url).send().await else { return Vec::new() };
        if !r.status().is_success() {
            return Vec::new();
        }
        r.text().await.map(|t| parse_feed(&t)).unwrap_or_default()
    }
}

/// `anilist:<id>` or `anilist:<id>:<episode>`.
pub fn parse_id(id: &str) -> Option<(u32, Option<u32>)> {
    let mut p = id.split(':');
    if p.next()? != "anilist" {
        return None;
    }
    let anime = p.next()?.parse().ok()?;
    let ep = match p.next() {
        Some(e) => Some(e.parse().ok()?),
        None => None,
    };
    if p.next().is_some() {
        return None;
    }
    Some((anime, ep))
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#34;", "\"").replace("&#39;", "'").replace("&apos;", "'").replace("&amp;", "&")
}

/// `7.6 GiB` → bytes.
pub fn parse_size(s: &str) -> Option<u64> {
    let mut it = s.split_whitespace();
    let n: f64 = it.next()?.replace(',', "").parse().ok()?;
    let mult = match it.next()?.to_ascii_lowercase().as_str() {
        "b" | "bytes" => 1.0,
        "kib" => 1024.0,
        "mib" => 1024.0 * 1024.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        "tib" => 1024.0_f64.powi(4),
        _ => return None,
    };
    Some((n * mult) as u64)
}

/// The items of nyaa.si's RSS answer. Entries that miss a title or a valid 40-hex hash are dropped.
pub fn parse_feed(xml: &str) -> Vec<Item> {
    let item = Regex::new(r"(?s)<item>(.*?)</item>").unwrap();
    let tag = |body: &str, name: &str| -> Option<String> {
        let re = Regex::new(&format!(r"(?s)<{0}>(.*?)</{0}>", regex::escape(name))).ok()?;
        re.captures(body).map(|c| unescape(c[1].trim()))
    };
    item.captures_iter(xml)
        .filter_map(|c| {
            let b = &c[1];
            let info_hash = tag(b, "nyaa:infoHash")?.to_lowercase();
            if info_hash.len() != 40 || !info_hash.bytes().all(|x| x.is_ascii_hexdigit()) {
                return None;
            }
            Some(Item {
                title: tag(b, "title")?,
                seeders: tag(b, "nyaa:seeders").and_then(|s| s.parse().ok()).unwrap_or(0),
                info_hash,
                category_id: tag(b, "nyaa:categoryId").unwrap_or_default(),
                size: tag(b, "nyaa:size").and_then(|s| parse_size(&s)),
                published: tag(b, "pubDate"),
            })
        })
        .collect()
}

/// Is `title` a release of exactly episode `ep`? Accepts `- 05`, `E05`, `[05]`, ` 05 `, `EP05`, `05v2`, `第05話`; refuses ranges
/// (`01-12`, `05~08`), batches and season packs, whose file cannot be chosen from here.
pub fn is_episode(title: &str, ep: u32) -> bool {
    let t = title.to_lowercase();
    // A batch / pack marker anywhere in the name rules it out, whatever numbers it carries.
    let batch = Regex::new(r"\b(batch|complete|collection|box\d*|bd-?box|season\s*\d+\s*(?:complete|batch|pack)|all episodes)\b|\b\d{1,3}\s*[-~]\s*\d{1,3}(?:[^\d]|$)|\b\d{1,3}\s*(?:\+|&)\s*\d{1,3}\b").unwrap();
    if batch.is_match(&t) {
        // `Show - 05 - Title` is not a range: only reject when both sides look like episode numbers (checked by the pattern above).
        // A release date or a resolution (`1920x1080`, `10-bit`) is not a range either.
        let cleaned = Regex::new(r"\b(?:1920x1080|1280x720|10-?bit|8-?bit|\d{4}-\d{2}-\d{2}|\d{1,3}\.\d)\b").unwrap().replace_all(&t, " ").to_string();
        if batch.is_match(&cleaned) {
            return false;
        }
    }
    let n = ep;
    let pats = [
        format!(r"s\d{{1,2}}\s?e0*{n}(?:v\d)?(?:[^0-9]|$)"),
        format!(r"(?:^|[^0-9])(?:e|ep|episode|#)\s?0*{n}(?:v\d)?(?:[^0-9]|$)"),
        format!(r"(?:\s-\s|\[)0*{n}(?:v\d)?(?:\]|\s|$|-)"),
        format!(r"第\s?0*{n}\s?話"),
        format!(r"\s0*{n}(?:v\d)?\s*[\[(\.]"),
    ];
    pats.iter().any(|p| Regex::new(p).map(|r| r.is_match(&t)).unwrap_or(false))
}

/// The season a name points at: `2nd Season`, `Season 2`, `S2`, `S02E05` → 2. `None` when it names no season.
pub fn season_of(text: &str) -> Option<u32> {
    let t = text.to_lowercase();
    let pats = [r"\b(\d{1,2})(?:st|nd|rd|th)\s+season\b", r"\bseason\s*(\d{1,2})\b", r"\bs(\d{1,2})(?:\b|e\d)"];
    pats.iter().find_map(|p| Regex::new(p).ok()?.captures(&t)?.get(1)?.as_str().parse().ok())
}

fn resolution_label(title: &str) -> &'static str {
    let t = title.to_lowercase();
    if t.contains("2160") || t.contains("4k") {
        "2160p"
    } else if t.contains("1080") {
        "1080p"
    } else if t.contains("720") {
        "720p"
    } else if t.contains("480") {
        "480p"
    } else {
        ""
    }
}

fn to_stream(i: &Item) -> Stream {
    let raw = i.category_id == "1_4" || addon_raw_marker(&i.title);
    let t = i.title.to_lowercase();
    // Embedded soft subtitles in several languages (not burned in): still no hard subs, but say what it is.
    let kind = if t.contains("multisub") || t.contains("multiple subtitle") || t.contains("multi-sub") { "MultiSub" } else if raw { "RAW" } else { "sub" };
    let name = [ "Nyaa", kind, resolution_label(&i.title)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    // The title carries the numbers the player reads (`👤 12 💾 1.4 GB`) and the release name.
    let size = i.size.map(|s| format!(" 💾 {:.1} GB", s as f64 / 1e9)).unwrap_or_default();
    Stream {
        name: Some(name),
        title: Some(format!("{}\n👤 {}{}", i.title, i.seeders, size)),
        info_hash: Some(i.info_hash.clone()),
        sources: TRACKERS.iter().map(|t| format!("tracker:{t}")).collect(),
        size: i.size,
        seeders: Some(i.seeders),
        ..Default::default()
    }
}

fn addon_raw_marker(title: &str) -> bool {
    let t = title.to_lowercase();
    t.split(|c: char| !c.is_alphanumeric()).any(|w| w == "raw" || w == "raws")
}

impl Addon for Nyaa {
    fn manifest(&self) -> Manifest {
        Manifest::parse(
            r#"{
              "id": "local.immersion.nyaa",
              "version": "0.1.0",
              "name": "Nyaa (raws first)",
              "description": "Episodes found on nyaa.si, releases without burned-in subtitles first",
              "types": ["series", "movie", "anime"],
              "resources": [{ "name": "stream", "types": ["series", "movie", "anime"], "idPrefixes": ["anilist:"] }],
              "idPrefixes": ["anilist:"]
            }"#,
        )
        .expect("manifest")
    }

    async fn streams(&self, _kind: &str, id: &str) -> Vec<Stream> {
        let Some((anime, ep)) = parse_id(id) else { return Vec::new() };
        if let Some((at, s)) = self.cache.lock().unwrap().get(id) {
            if at.elapsed() < Duration::from_secs(600) {
                return s.clone();
            }
        }
        let titles = self.titles(anime).await;
        if titles.is_empty() {
            return Vec::new();
        }
        // The two main names, with the episode number the way release names write it. Raw category first, everything after.
        let mut items: Vec<Item> = Vec::new();
        for t in titles.iter().take(2) {
            let q = match ep {
                Some(e) => format!("{t} {e:02}"),
                None => t.clone(),
            };
            let (raws, all) = tokio::join!(self.feed(&q, "1_4"), self.feed(&q, "1_0"));
            for i in raws.into_iter().chain(all) {
                if !items.iter().any(|x| x.info_hash == i.info_hash) {
                    items.push(i);
                }
            }
            if items.len() >= 8 {
                break;
            }
        }
        if let Some(e) = ep {
            items.retain(|i| is_episode(&i.title, e));
        }
        // The release must really be about this anime: the title searched must appear in the name.
        let needles: Vec<String> = titles.iter().filter(|t| t.is_ascii()).map(|t| t.to_lowercase()).collect();
        items.retain(|i| {
            let n = i.title.to_lowercase();
            needles.is_empty() || needles.iter().any(|t| n.contains(t.as_str()))
        });
        // The anime asked for has no season in its title (the first one): a release of "2nd Season" / "S2" is another cour,
        // even though its name starts the same way and has the same episode number.
        if !titles.iter().any(|t| season_of(t).is_some()) {
            items.retain(|i| season_of(&i.title).is_none_or(|n| n <= 1));
        }
        items.retain(|i| i.seeders > 0);
        items.sort_by(|a, b| {
            let ra = a.category_id == "1_4" || addon_raw_marker(&a.title);
            let rb = b.category_id == "1_4" || addon_raw_marker(&b.title);
            rb.cmp(&ra).then(b.seeders.cmp(&a.seeders))
        });
        items.truncate(25);
        let streams: Vec<Stream> = items.iter().map(to_stream).collect();
        self.cache.lock().unwrap().insert(id.to_string(), (Instant::now(), streams.clone()));
        streams
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSS: &str = r##"<?xml version="1.0"?><rss xmlns:nyaa="https://nyaa.si/xmlns/nyaa" version="2.0"><channel>
<item><title>[Raws] Sousou no Frieren - 05 (WEB 1080p x264 AAC)</title><nyaa:seeders>35</nyaa:seeders><nyaa:infoHash>8E4E8471B226E311EB7B3B77476EEC7834052DBD</nyaa:infoHash><nyaa:categoryId>1_4</nyaa:categoryId><nyaa:size>1.4 GiB</nyaa:size><pubDate>Sat, 17 Oct 2026 15:42:41 -0000</pubDate></item>
<item><title>[Group] Sousou no Frieren &amp; friends - 05 [1080p]</title><nyaa:seeders>9</nyaa:seeders><nyaa:infoHash>89e33e8eac2caf3272abd1f6ec0c483bcf63fdd3</nyaa:infoHash><nyaa:categoryId>1_2</nyaa:categoryId><nyaa:size>700 MiB</nyaa:size></item>
<item><title>no hash here</title><nyaa:seeders>1</nyaa:seeders><nyaa:infoHash>zzz</nyaa:infoHash></item>
</channel></rss>"##;

    #[test]
    fn the_feed_is_parsed_and_unusable_entries_are_dropped() {
        let v = parse_feed(RSS);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].info_hash, "8e4e8471b226e311eb7b3b77476eec7834052dbd");
        assert_eq!(v[0].seeders, 35);
        assert_eq!(v[0].size, Some((1.4 * 1024.0 * 1024.0 * 1024.0) as u64));
        assert!(v[1].title.contains("& friends"), "{:?}", v[1].title);
    }

    #[test]
    fn ids_are_read_strictly() {
        assert_eq!(parse_id("anilist:154587:5"), Some((154587, Some(5))));
        assert_eq!(parse_id("anilist:154587"), Some((154587, None)));
        for bad in ["kitsu:1:2", "anilist:x", "anilist:1:2:3", "anilist:1:x", ""] {
            assert_eq!(parse_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_releases_of_exactly_the_episode_asked_are_kept() {
        for t in ["[Erai-raws] Show - 05 [1080p][Multiple Subtitle]", "[SubsPlease] Show - 05 (1080p) [ABCD1234].mkv", "Show S01E05 1080p WEB-DL", "[Group] Show [05][1080p]", "Show - 05v2 [720p]", "Show 第05話"] {
            assert!(is_episode(t, 5), "{t}");
        }
        for t in ["[Group] Show - 01-12 [BD 1080p]", "[Group] Show (Batch) 1080p", "[Group] Show - 06 [1080p]", "Show Season 1 Complete 1080p", "[Group] Show - 50 [1080p]", "Show 05-08 1080p", "[Group] Show BD Box", "[DBD-Raws][Show][05-08TV+特典映像][BOX2][1080P][BDRip]"] {
            assert!(!is_episode(t, 5), "{t}");
        }
        // a resolution, a bit depth or a date is not a range
        assert!(is_episode("[Group] Show - 05 [1920x1080 10-bit]", 5));
        assert!(is_episode("[Group] Show - 05 [2026-10-17]", 5));
    }

    #[test]
    fn seasons_are_told_apart() {
        assert_eq!(season_of("[Erai-raws] Sousou no Frieren 2nd Season - 05 [1080p]"), Some(2));
        assert_eq!(season_of("[Group] Show S2 - 05 (WEB)"), Some(2));
        assert_eq!(season_of("Show S02E05 1080p"), Some(2));
        assert_eq!(season_of("Show Season 3 - 05"), Some(3));
        assert_eq!(season_of("[Group] Show - 05 [1080p]"), None);
    }

    #[test]
    fn sizes_are_read() {
        assert_eq!(parse_size("1 KiB"), Some(1024));
        assert_eq!(parse_size("2.5 MiB"), Some(2_621_440));
        assert_eq!(parse_size("lots"), None);
    }

    #[test]
    fn a_stream_carries_hash_trackers_seeders_and_the_raw_label() {
        let s = to_stream(&parse_feed(RSS)[0]);
        assert_eq!(s.name.as_deref(), Some("Nyaa · RAW · 1080p"));
        assert!(s.title.as_deref().unwrap().contains("👤 35"));
        assert_eq!(s.info_hash.as_deref(), Some("8e4e8471b226e311eb7b3b77476eec7834052dbd"));
        assert!(s.sources.iter().all(|t| t.starts_with("tracker:")) && s.sources.len() == 5);
        assert_eq!(s.seeders, Some(35));
    }
}
