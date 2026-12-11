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
    pub published: Option<i64>,
    pub sub_langs: Vec<String>,
    pub playable: bool,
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
    StreamMeta {
        resolution,
        codec,
        size: s.size,
        published: s.published,
        sub_langs: s.sub_langs.iter().map(|l| norm_lang(l)).collect(),
        playable: s.is_playable(),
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
        SortKey::Quality => b.1.resolution.cmp(&a.1.resolution).then(b.1.size.cmp(&a.1.size)),
        SortKey::Size => b.1.size.cmp(&a.1.size),
        SortKey::Date => b.1.published.cmp(&a.1.published),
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
