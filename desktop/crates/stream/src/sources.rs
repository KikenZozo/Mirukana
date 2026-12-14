use anyhow::{Context, Result};

/// A torrent release that may contain the wanted episode.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub title: String,
    pub info_hash: String,
    pub seeders: u32,
    pub size_bytes: u64,
    pub is_raw: bool,
    pub is_batch: bool,
}

/// Where a release comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SourceKind {
    #[default]
    Any,
    BluRay,
    Web,
    Tv,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Toutes origines",
            Self::BluRay => "Blu-ray",
            Self::Web => "WEB",
            Self::Tv => "TV / Raw",
        }
    }
}

/// User preferences for picking a release (saved in the settings).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StreamPrefs {
    /// 0 = automatic, otherwise 720 / 1080 / 2160.
    pub resolution: u32,
    pub source: SourceKind,
    /// Skip the source list and start the best match right away.
    pub auto_play: bool,
}

impl Default for StreamPrefs {
    fn default() -> Self {
        Self { resolution: 0, source: SourceKind::Any, auto_play: false }
    }
}

impl Candidate {
    /// Vertical resolution parsed from the release name (`1080p`, `4K`, `1920x1080`…).
    pub fn resolution(&self) -> Option<u32> {
        let t = self.title.to_lowercase();
        if t.contains("2160p") || t.contains("4k") || t.contains("uhd") {
            Some(2160)
        } else if t.contains("1080") {
            Some(1080)
        } else if t.contains("720") {
            Some(720)
        } else if t.contains("480") {
            Some(480)
        } else {
            None
        }
    }

    pub fn kind(&self) -> SourceKind {
        let t = self.title.to_lowercase();
        if t.contains("bd") && (t.contains("[bd") || t.contains("(bd") || t.contains(" bd") || t.contains("bdrip"))
            || t.contains("blu-ray")
            || t.contains("bluray")
            || t.contains("bdmv")
            || t.contains("remux")
        {
            SourceKind::BluRay
        } else if t.contains("web") || t.contains("netflix") || t.contains("amzn") || t.contains("crunchyroll") || t.contains("cr ") {
            SourceKind::Web
        } else if self.is_raw || t.contains("tv") || t.contains("hdtv") {
            SourceKind::Tv
        } else {
            SourceKind::Any
        }
    }

    /// Compact badges for the source list: `1080p · Blu-ray · HEVC · Dual audio · RAW`.
    pub fn badges(&self) -> Vec<String> {
        let t = self.title.to_lowercase();
        let mut v = Vec::new();
        if let Some(r) = self.resolution() {
            v.push(if r == 2160 { "4K".to_string() } else { format!("{r}p") });
        }
        match self.kind() {
            SourceKind::Any => {}
            k => v.push(k.label().to_string()),
        }
        if t.contains("hevc") || t.contains("x265") || t.contains("h265") {
            v.push("HEVC".into());
        } else if t.contains("av1") {
            v.push("AV1".into());
        }
        if t.contains("10bit") || t.contains("10-bit") {
            v.push("10-bit".into());
        }
        if t.contains("dual") {
            v.push("Double audio".into());
        }
        if self.is_raw {
            v.push("RAW".into());
        }
        if self.is_batch {
            v.push("Batch".into());
        }
        v
    }

    pub fn magnet(&self) -> String {
        const TRACKERS: [&str; 5] = [
            "http://nyaa.tracker.wf:7777/announce",
            "udp://open.stealth.si:80/announce",
            "udp://tracker.opentrackr.org:1337/announce",
            "udp://exodus.desync.com:6969/announce",
            "udp://tracker.torrent.eu.org:451/announce",
        ];
        let mut m = format!(
            "magnet:?xt=urn:btih:{}&dn={}",
            self.info_hash,
            url_encode(&self.title)
        );
        for t in TRACKERS {
            m.push_str("&tr=");
            m.push_str(&url_encode(t));
        }
        m
    }

    pub fn size_human(&self) -> String {
        let gib = self.size_bytes as f64 / 1_073_741_824.0;
        if gib >= 1.0 {
            format!("{gib:.1} GiB")
        } else {
            format!("{:.0} MiB", self.size_bytes as f64 / 1_048_576.0)
        }
    }
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn tag<'a>(item: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let s = item.find(&open)? + open.len();
    let e = item[s..].find(&close)? + s;
    Some(item[s..e].trim())
}

fn unescape(s: &str) -> String {
    let s = s.trim();
    let s = s
        .strip_prefix("<![CDATA[")
        .and_then(|x| x.strip_suffix("]]>"))
        .unwrap_or(s);
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn parse_size(s: &str) -> u64 {
    let mut it = s.split_whitespace();
    let n: f64 = it.next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
    let mult = match it.next().unwrap_or("") {
        "GiB" => 1_073_741_824.0,
        "MiB" => 1_048_576.0,
        "KiB" => 1024.0,
        _ => 1.0,
    };
    (n * mult) as u64
}

fn fetch_rss(query: &str, category: &str) -> Result<Vec<Candidate>> {
    let url = format!(
        "https://nyaa.si/?page=rss&q={}&c={category}&f=0&s=seeders&o=desc",
        url_encode(query)
    );
    let xml: String = ureq::get(&url)
        .header("User-Agent", "Mirukana/2.0")
        .call()
        .context("Unable to reach nyaa.si")?
        .body_mut()
        .read_to_string()?;

    Ok(parse_rss(&xml, category))
}

fn parse_rss(xml: &str, category: &str) -> Vec<Candidate> {
    let mut out = Vec::new();
    for chunk in xml.split("<item>").skip(1) {
        let item = chunk.split("</item>").next().unwrap_or(chunk);
        let (Some(title), Some(hash)) = (tag(item, "title"), tag(item, "nyaa:infoHash")) else {
            continue;
        };
        let title = unescape(title);
        let lower = title.to_lowercase();
        out.push(Candidate {
            is_raw: category == "1_4" || lower.contains("raw"),
            is_batch: lower.contains("batch") || lower.contains("complete") || has_range(&title),
            title,
            info_hash: hash.to_lowercase(),
            seeders: tag(item, "nyaa:seeders").and_then(|s| s.parse().ok()).unwrap_or(0),
            size_bytes: tag(item, "nyaa:size").map(parse_size).unwrap_or(0),
        });
    }
    out
}

/// `01-12`, `01~12`, `E01-E12`… (a batch, not a single episode)
fn has_range(title: &str) -> bool {
    let b = title.as_bytes();
    let mut i = 0;
    while i + 4 < b.len() {
        if b[i].is_ascii_digit()
            && b[i + 1].is_ascii_digit()
            && matches!(b[i + 2], b'-' | b'~')
            && b[i + 3].is_ascii_digit()
            && b[i + 4].is_ascii_digit()
        {
            // 2-digit range, ignore resolutions like 10-bit (handled by the digits check) and dates
            let a = (b[i] - b'0') * 10 + (b[i + 1] - b'0');
            let z = (b[i + 3] - b'0') * 10 + (b[i + 4] - b'0');
            if z > a && z < 200 && (i == 0 || !b[i - 1].is_ascii_digit()) {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Does this release title mention episode `ep` as a single episode?
fn matches_episode(title: &str, ep: u32) -> bool {
    let t = title.to_lowercase();
    let pats = [
        format!(" - {ep:02} "),
        format!(" - {ep:02}v"),
        format!(" - {ep:02}["),
        format!(" - {ep:02}("),
        format!(" - {ep:03} "),
        format!(" - {ep} "),
        format!(" e{ep:02} "),
        format!("_{ep:02}_"),
        format!("[{ep:02}]"),
        format!(" #{ep:02}"),
    ];
    let t_padded = format!("{t} ");
    pats.iter().any(|p| t_padded.contains(p.as_str())) || t_padded.contains(&format!(" - {ep:02}."))
}

/// The single episode number a release title announces (`S03E11`, `E11`, ` - 11 `), if any.
pub fn detect_episode(title: &str) -> Option<u32> {
    let t = title.to_lowercase();
    let b = t.as_bytes();
    let number_at = |start: usize| -> Option<(u32, usize)> {
        let mut e = start;
        while e < b.len() && b[e].is_ascii_digit() {
            e += 1;
        }
        if e > start && e - start <= 3 { t[start..e].parse().ok().map(|n| (n, e)) } else { None }
    };
    // S03E11 / E11 (an `e` that follows a digit or a space, then 2-3 digits that end there)
    for i in 1..b.len() {
        if b[i] == b'e' && (b[i - 1].is_ascii_digit() || b[i - 1] == b' ') && let Some((n, end)) = number_at(i + 1) {
            let sxx = b[i - 1].is_ascii_digit();
            if (sxx || end - (i + 1) >= 2) && !b.get(end).is_some_and(|c| c.is_ascii_alphanumeric()) {
                return Some(n);
            }
        }
    }
    // "Title - 11 [1080p]"
    let mut from = 0;
    while let Some(k) = t[from..].find(" - ") {
        let start = from + k + 3;
        if let Some((n, end)) = number_at(start)
            && b.get(end).is_none_or(|c| matches!(c, b' ' | b'[' | b'(' | b'v' | b'.' | b'_'))
        {
            return Some(n);
        }
        from = start;
    }
    None
}

fn score(c: &Candidate, ep: Option<u32>) -> i64 {
    let t = c.title.to_lowercase();
    let mut s = c.seeders.min(500) as i64;
    if c.is_raw {
        s += 400; // Japanese immersion: raws (clean JP audio) first
    }
    if let Some(ep) = ep
        && matches_episode(&c.title, ep)
        && !c.is_batch
    {
        s += 300; // single-episode release: starts streaming right away
    }
    if let Some(ep) = ep
        && !c.is_batch
        && let Some(found) = detect_episode(&c.title)
        && found != ep
    {
        s -= 5_000; // another episode of the same show
    }
    if t.contains("1080p") {
        s += 80;
    } else if t.contains("720p") {
        s += 60;
    } else if t.contains("2160p") || t.contains("4k") {
        s -= 150;
    }
    if t.contains("hevc") || t.contains("x265") {
        s -= 20; // heavier to decode while streaming
    }
    if c.seeders == 0 {
        s -= 10_000;
    }
    s
}

/// Re-orders candidates for the user's preferences (best first).
pub fn rank_candidates(list: &mut [Candidate], episode: u32, prefs: &StreamPrefs) {
    list.sort_by_key(|c| {
        let mut s = score(c, Some(episode));
        if prefs.resolution != 0 {
            if c.resolution() == Some(prefs.resolution) {
                s += 600;
            } else if c.resolution().is_some() {
                s -= 150;
            }
        }
        if prefs.source != SourceKind::Any && c.kind() == prefs.source {
            s += 400;
        }
        std::cmp::Reverse(s)
    });
}

/// Search Nyaa for an episode, best candidate first. Raw releases are preferred but
/// subbed releases are used as a fallback.
pub fn search_sources(titles: &[String], episode: u32) -> Result<Vec<Candidate>> {
    let mut all: Vec<Candidate> = Vec::new();
    let mut last_err = None;
    for title in titles.iter().filter(|t| !t.trim().is_empty()).take(2) {
        for cat in ["1_4", "1_0"] {
            for q in [format!("{title} {episode:02}"), title.clone()] {
                match fetch_rss(&q, cat) {
                    Ok(v) => all.extend(v),
                    Err(e) => last_err = Some(e),
                }
            }
        }
        if all.iter().any(|c| c.seeders > 0) {
            break;
        }
    }
    if all.is_empty() {
        if let Some(e) = last_err {
            return Err(e);
        }
        return Ok(all);
    }
    all.sort_by(|a, b| a.info_hash.cmp(&b.info_hash));
    all.dedup_by(|a, b| a.info_hash == b.info_hash);
    all.sort_by_key(|c| std::cmp::Reverse(score(c, Some(episode))));
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::detect_episode;

    #[test]
    fn episode_numbers_are_read_from_release_names() {
        assert_eq!(detect_episode("[Erai-raws] Kusuriya no Hitorigoto 3rd Season - 11 [1080p CR WEB-DL AVC AAC][MultiSub][A166B003]"), Some(11));
        assert_eq!(detect_episode("The Apothecary Diaries S03E11 SUBFRENCH 1080p CR WEB-DL"), Some(11));
        assert_eq!(detect_episode("[SubsPlease] Sousou no Frieren - 03v2 (1080p) [ABCD1234].mkv"), Some(3));
        assert_eq!(detect_episode("Show Name E07 1080p"), Some(7));
        assert_eq!(detect_episode("[Group] Show (BD 1080p HEVC x265 10bit) [Dual Audio]"), None);
        assert_eq!(detect_episode("[Group] Show - 2024 Remaster [1080p]"), None);
    }

    use super::*;

    #[test]
    fn other_episodes_rank_below_the_wanted_one() {
        let mk = |t: &str, seeders| Candidate { title: t.into(), info_hash: t.into(), seeders, size_bytes: 0, is_raw: true, is_batch: false };
        let mut v = vec![
            mk("[Erai-raws] Show 3rd Season - 11 [1080p CR WEB-DL]", 4000),
            mk("[Erai-raws] Show 3rd Season - 01 [1080p CR WEB-DL]", 300),
        ];
        rank_candidates(&mut v, 1, &StreamPrefs::default());
        assert!(v[0].title.contains("- 01"));
        assert!(!v[0].is_batch, "the word season alone does not make a batch");
    }

    #[test]
    fn episode_matching() {
        assert!(matches_episode("[Group] Show - 05 [1080p].mkv", 5));
        assert!(!matches_episode("[Group] Show - 15 [1080p].mkv", 5));
        assert!(has_range("[Group] Show - 01-12 [BD]"));
        assert!(!has_range("[Group] Show - 05 [1080p]"));
    }

    #[test]
    fn parses_nyaa_rss() {
        let xml = r#"<rss><channel><item><title>[Grp] Show - 05 (1080p) &amp; more.mkv</title>
<nyaa:seeders>42</nyaa:seeders><nyaa:infoHash>ABCDEF0123456789ABCDEF0123456789ABCDEF01</nyaa:infoHash>
<nyaa:size>1.4 GiB</nyaa:size></item></channel></rss>"#;
        let v = parse_rss(xml, "1_4");
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].seeders, 42);
        assert!(v[0].is_raw && !v[0].is_batch);
        assert_eq!(v[0].info_hash, "abcdef0123456789abcdef0123456789abcdef01");
        assert!(v[0].title.contains("& more"));
        assert!(v[0].size_bytes > 1_400_000_000);
    }

    #[test]
    fn badges_and_ranking() {
        let mk = |t: &str, seeders| Candidate {
            title: t.into(),
            info_hash: t.into(),
            seeders,
            size_bytes: 0,
            is_raw: false,
            is_batch: false,
        };
        let bd = mk("[G] Show - 05 [BD 1080p HEVC 10bit]", 5);
        let web = mk("[G] Show - 05 [WEB 720p]", 50);
        assert_eq!(bd.kind(), SourceKind::BluRay);
        assert_eq!(web.kind(), SourceKind::Web);
        assert_eq!(bd.resolution(), Some(1080));
        assert!(bd.badges().contains(&"HEVC".to_string()));
        let mut v = vec![web.clone(), bd.clone()];
        rank_candidates(&mut v, 5, &StreamPrefs { resolution: 1080, source: SourceKind::BluRay, auto_play: false });
        assert_eq!(v[0].title, bd.title);
    }

    #[test]
    fn magnet_is_valid() {
        let c = Candidate {
            title: "A B".into(),
            info_hash: "abc".into(),
            seeders: 1,
            size_bytes: 0,
            is_raw: false,
            is_batch: false,
        };
        assert!(c.magnet().starts_with("magnet:?xt=urn:btih:abc&dn=A%20B&tr="));
    }
}
