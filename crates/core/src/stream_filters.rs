//! Stream filters and sorting. Advanced filters are the Supporter feature
//! [`Feature::AdvancedStreamFilters`]; without a licence the list is sorted by quality, only.
//!
//! Filters are **non-destructive**: the outcome always carries every source (`all`) and the
//! indexes of those that pass (`shown`), so the UI can offer "show all sources".

use addon_protocol::Stream;
use licensing::{Feature, FeatureGate};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    H264,
    H265,
    Av1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    #[default]
    Quality,
    Size,
    Date,
    Seeders,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StreamFilter {
    /// 480 / 720 / 1080 / 2160.
    #[serde(default)]
    pub min_resolution: Option<u32>,
    #[serde(default)]
    pub codec: Option<Codec>,
    #[serde(default)]
    pub sub_lang: Option<String>,
    /// Only sources the player can open directly.
    #[serde(default)]
    pub direct_only: bool,
    #[serde(default)]
    pub sort: SortKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StreamMeta {
    pub resolution: Option<u32>,
    pub codec: Option<Codec>,
    pub size: Option<u64>,
    /// Peers sharing a hash source: the declared `seeders`, else read from the title (`👤 12`, `12 seeders`).
    pub seeders: Option<u32>,
    pub published: Option<i64>,
    pub sub_langs: Vec<String>,
    pub playable: bool,
    /// What the release says about its subtitles, read from the title: see [`SubsKind`].
    pub subs: Option<SubsKind>,
}

/// What a release's name says about subtitles. For immersion the useful one is `Raw`: the picture has no burned-in text,
/// so Japanese subtitles (found on the subtitle sources, or in the file) are the only ones on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SubsKind {
    /// "Raw" release: no subtitles drawn into the picture.
    Raw,
    /// Subtitles drawn into the picture (hard-subbed): they cannot be removed and Japanese ones cannot be added.
    Hard,
}

/// Reads the release name. Conservative: `None` when nothing in the name says either way.
pub fn subs_kind(text: &str) -> Option<SubsKind> {
    let t = text.to_lowercase();
    let words: Vec<&str> = t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |w: &str| words.contains(&w);
    if has("hardsub") || has("hardsubbed") || has("hardsubs") || t.contains("hard sub") || t.contains("hard-sub") || t.contains("hardcoded") || t.contains("hard coded") {
        return Some(SubsKind::Hard);
    }
    if has("raw") || has("raws") || t.contains("no sub") || t.contains("nosub") || t.contains("raw-") {
        return Some(SubsKind::Raw);
    }
    None
}

/// Number of seeders written in a free-text title: `👤 12`, `Seeders: 12`, `12 seeds`, `S:12`.
pub fn parse_seeders(text: &str) -> Option<u32> {
    let lower = text.to_lowercase();
    let digits_after = |s: &str| -> Option<u32> {
        let d: String = s.trim_start_matches(|c: char| c.is_whitespace() || c == ':' || c == '=').chars().take_while(|c| c.is_ascii_digit()).collect();
        d.parse().ok()
    };
    for marker in ["👤", "seeders", "seeder", "seeds", "seed", "s:"] {
        let mut from = 0;
        while let Some(i) = lower[from..].find(marker) {
            let at = from + i;
            let (before, after) = (&lower[..at], &lower[at + marker.len()..]);
            // `marker` followed by a number (`👤 12`, `seeders: 12`) or preceded by one (`12 seeds`)
            if marker != "s:" || before.chars().last().is_none_or(|c| !c.is_alphanumeric()) {
                if let Some(n) = digits_after(after) {
                    return Some(n);
                }
            }
            if marker != "👤" && marker != "s:" {
                let b: String = before.trim_end().chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
                if let Ok(n) = b.parse() {
                    return Some(n);
                }
            }
            from = at + marker.len();
        }
    }
    None
}

/// Size written in a free-text title: `💾 1.4 GB`, `850 MB`, `2.1GiB`.
pub fn parse_size(text: &str) -> Option<u64> {
    let t = text.replace(',', ".");
    let chars: Vec<char> = t.chars().collect();
    for (i, _) in chars.iter().enumerate() {
        let rest: String = chars[i..].iter().collect();
        let num: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if num.is_empty() || !num.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        if i > 0 && (chars[i - 1].is_ascii_digit() || chars[i - 1] == '.') {
            continue;
        }
        let unit: String = rest[num.len()..].trim_start().chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_lowercase();
        let mult: f64 = match unit.as_str() {
            "gb" | "gib" | "go" => 1e9,
            "mb" | "mib" | "mo" => 1e6,
            "tb" | "tib" | "to" => 1e12,
            _ => continue,
        };
        if let Ok(v) = num.parse::<f64>() {
            return Some((v * mult) as u64);
        }
    }
    None
}

fn norm_lang(l: &str) -> String {
    match l.to_lowercase().as_str() {
        "jpn" | "ja" | "jp" => "ja".into(),
        "eng" | "en" => "en".into(),
        "fre" | "fra" | "fr" => "fr".into(),
        other => other.into(),
    }
}

/// What can be learnt about a source: declared hints first, the title/name otherwise.
pub fn describe(s: &Stream) -> StreamMeta {
    let text = format!("{} {}", s.name.as_deref().unwrap_or(""), s.title.as_deref().unwrap_or("")).to_lowercase();
    let resolution = if text.contains("2160") || text.contains("4k") || text.contains("uhd") {
        Some(2160)
    } else if text.contains("1080") {
        Some(1080)
    } else if text.contains("720") {
        Some(720)
    } else if text.contains("480") {
        Some(480)
    } else {
        None
    };
    let codec = if text.contains("av1") {
        Some(Codec::Av1)
    } else if ["x265", "h265", "h.265", "hevc"].iter().any(|k| text.contains(k)) {
        Some(Codec::H265)
    } else if ["x264", "h264", "h.264", "avc"].iter().any(|k| text.contains(k)) {
        Some(Codec::H264)
    } else {
        None
    };
    let raw = format!("{} {}", s.name.as_deref().unwrap_or(""), s.title.as_deref().unwrap_or(""));
    StreamMeta {
        resolution,
        codec,
        size: s.size.or_else(|| parse_size(&raw)),
        seeders: s.seeders.or_else(|| parse_seeders(&raw)),
        published: s.published,
        sub_langs: s.sub_langs.iter().map(|l| norm_lang(l)).collect(),
        playable: s.is_playable(),
        subs: subs_kind(&raw),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FilterOutcome {
    /// Every source, in the effective order.
    pub all: Vec<Stream>,
    pub meta: Vec<StreamMeta>,
    pub views: Vec<SourceView>,
    /// Indexes into `all` of the sources that pass the filters.
    pub shown: Vec<usize>,
    /// True when the requested filters/sort needed the Supporter feature and were not applied.
    pub locked: bool,
}

pub fn apply(gate: &FeatureGate, streams: Vec<Stream>, requested: &StreamFilter) -> FilterOutcome {
    let unlocked = gate.is_enabled(Feature::AdvancedStreamFilters);
    let locked = !unlocked && *requested != StreamFilter::default();
    let filter = if unlocked { requested.clone() } else { StreamFilter::default() };

    let mut pairs: Vec<(Stream, StreamMeta)> = streams.into_iter().map(|s| {
        let m = describe(&s);
        (s, m)
    }).collect();
    pairs.sort_by(|a, b| match filter.sort {
        SortKey::Quality => b.1.resolution.cmp(&a.1.resolution).then(b.1.seeders.cmp(&a.1.seeders)).then(b.1.size.cmp(&a.1.size)),
        SortKey::Size => b.1.size.cmp(&a.1.size),
        SortKey::Date => b.1.published.cmp(&a.1.published),
        SortKey::Seeders => b.1.seeders.cmp(&a.1.seeders).then(b.1.resolution.cmp(&a.1.resolution)),
    });

    // This is an immersion application: releases without burned-in subtitles come first, whatever the sort (stable: the
    // chosen order is kept inside each group). Nothing is hidden.
    pairs.sort_by_key(|(_, m)| match m.subs {
        Some(SubsKind::Raw) => 0,
        Some(SubsKind::Hard) => 2,
        None => 1,
    });

    let want_lang = filter.sub_lang.as_deref().map(norm_lang);
    let shown = pairs
        .iter()
        .enumerate()
        .filter(|(_, (_, m))| {
            filter.min_resolution.is_none_or(|r| m.resolution.is_some_and(|x| x >= r))
                && filter.codec.is_none_or(|c| m.codec == Some(c))
                && want_lang.as_ref().is_none_or(|l| m.sub_langs.contains(l))
                && (!filter.direct_only || m.playable)
        })
        .map(|(i, _)| i)
        .collect();
    let views = pairs.iter().map(|(s, _)| source_view(s)).collect();
    let (all, meta) = pairs.into_iter().unzip();
    FilterOutcome { all, meta, views, shown, locked }
}

/// Shown on a hash source in a build that has no local streaming engine (the web build).
pub const UNSUPPORTED_P2P_LABEL: &str = "Source lisible uniquement dans l'application de bureau";

/// `infoHash` as the protocol defines it: 40 hexadecimal characters.
fn is_info_hash(h: &str) -> bool {
    h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What the UI draws for one source. A source that cannot be played is **never hidden and never
/// silent**: it is listed, disabled, with an explicit reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceView {
    pub label: String,
    pub addon_id: String,
    pub playable: bool,
    /// Present exactly when `playable` is false.
    pub disabled_reason: Option<String>,
    /// The source has no URL but a valid `infoHash` + optional `fileIdx`: a host that has the local streaming engine
    /// (the desktop application) can open it, the others show `disabled_reason`. Always false when `playable`.
    pub engine: bool,
}

pub fn source_view(s: &Stream) -> SourceView {
    let label = [s.name.as_deref(), s.title.as_deref()].iter().flatten().copied().collect::<Vec<_>>().join(" — ");
    let playable = s.is_playable();
    let engine = !playable && s.info_hash.as_deref().is_some_and(is_info_hash);
    let disabled_reason = if playable {
        None
    } else if engine {
        Some(UNSUPPORTED_P2P_LABEL.to_string())
    } else {
        Some("Source sans adresse lisible".to_string())
    };
    SourceView {
        label: if label.is_empty() { "Source sans nom".into() } else { label },
        addon_id: s.addon_id.clone().unwrap_or_default(),
        playable,
        disabled_reason,
        engine,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_and_hardsub_releases_are_recognised_from_the_name() {
        assert_eq!(subs_kind("[Raws] Show - 05 [1080p]"), Some(SubsKind::Raw));
        assert_eq!(subs_kind("Show S01E05 1080p WEB-DL RAW"), Some(SubsKind::Raw));
        assert_eq!(subs_kind("[Group] Show - 05 (BD 1080p) [NoSub]"), Some(SubsKind::Raw));
        assert_eq!(subs_kind("[Group] Show - 05 [1080p][HardSub]"), Some(SubsKind::Hard));
        assert_eq!(subs_kind("Show 05 hard sub English"), Some(SubsKind::Hard));
        // not fooled by words that merely contain the letters, and silent when the name says nothing
        assert_eq!(subs_kind("Drawn Together 05 [1080p]"), None);
        assert_eq!(subs_kind("[Erai-raws] Show - 05 [1080p][Multiple Subtitle]"), Some(SubsKind::Raw));
        assert_eq!(subs_kind("[Group] Show - 05 [1080p]"), None);
        // hard wins when both appear ("raw" in a group name next to a hard-sub tag)
        assert_eq!(subs_kind("[Raw Group] Show 05 HardSub"), Some(SubsKind::Hard));
    }

    #[test]
    fn raw_releases_come_first_and_nothing_is_hidden() {
        let s = |t: &str, seeders: u32| Stream { title: Some(format!("{t} 1080p")), info_hash: Some("a".repeat(40)), seeders: Some(seeders), ..Default::default() };
        let gate = FeatureGate::new(licensing::LicenseStatus::None);
        let out = apply(&gate, vec![s("Show 05 HardSub", 900), s("Show 05", 500), s("[Raws] Show 05", 3)], &StreamFilter::default());
        let order: Vec<_> = out.all.iter().map(|x| x.title.clone().unwrap()).collect();
        assert_eq!(order, ["[Raws] Show 05 1080p", "Show 05 1080p", "Show 05 HardSub 1080p"]);
        assert_eq!(out.shown.len(), 3);
    }

    #[test]
    fn seeders_are_read_from_titles() {
        assert_eq!(parse_seeders("Show - 05 [1080p]\n👤 25 💾 1.4 GB ⚙️ Indexer"), Some(25));
        assert_eq!(parse_seeders("Seeders: 7"), Some(7));
        assert_eq!(parse_seeders("12 seeds"), Some(12));
        assert_eq!(parse_seeders("S:3 L:1"), Some(3));
        assert_eq!(parse_seeders("Show 1080p HEVC"), None);
        assert_eq!(parse_seeders("Episodes 1080p"), None, "`s` inside a word is not a marker");
        assert_eq!(parse_seeders("👤 0"), Some(0));
    }

    #[test]
    fn sizes_are_read_from_titles() {
        assert_eq!(parse_size("👤 25 💾 1.4 GB ⚙️ x"), Some(1_400_000_000));
        assert_eq!(parse_size("850 MB"), Some(850_000_000));
        assert_eq!(parse_size("2,1 Go"), Some(2_100_000_000));
        assert_eq!(parse_size("2.1GiB"), Some(2_100_000_000));
        assert_eq!(parse_size("Show 05 1080p"), None);
    }

    #[test]
    fn the_declared_hint_wins_over_the_title() {
        let s = Stream { title: Some("👤 25 💾 1.4 GB".into()), seeders: Some(99), size: Some(5), ..Default::default() };
        let m = describe(&s);
        assert_eq!((m.seeders, m.size), (Some(99), Some(5)));
        let m = describe(&Stream { title: Some("👤 25 💾 1.4 GB".into()), ..Default::default() });
        assert_eq!((m.seeders, m.size), (Some(25), Some(1_400_000_000)));
    }
}
