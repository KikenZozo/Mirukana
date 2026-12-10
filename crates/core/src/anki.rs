//! Flashcard backup and Anki exchange.
//!
//! **Free for everyone (basic feature, the user's own data is never held hostage):**
//! [`backup_csv`] / [`restore_csv`] (raw CSV, the escape hatch and its restoration) and
//! [`export_json`] / [`import_json`] (neutral, documented JSON).
//!
//! **Supporter ([`Feature::AnkiExport`]):** the Anki-formatted CSV ([`export_csv`], columns
//! `Front,Back,Tags,Deck`, advanced tags) and the enriched import ([`import_anki_csv`]: column
//! mapping, duplicate handling, tags kept). In Anki: File → Import, map Front/Back/Tags and tick
//! "Allow HTML in fields".
//!
//! Native APKG (zip of SQLite + media) is *reportée*: it needs an audio/screenshot capture
//! pipeline that does not exist yet. See `docs/feature-gates.md`.

use licensing::{Feature, FeatureGate};

use crate::error::{FeatureError, FeatureResult};
use crate::flashcards::Flashcard;

pub const HEADER: &str = "Front,Back,Tags,Deck";

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace(['\r', '\n'], " ")
}

fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn timestamp(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, (t % 3600) / 60, t % 60)
    } else {
        format!("{:02}:{:02}", t / 60, t % 60)
    }
}

fn parse_timestamp(s: &str) -> f64 {
    s.split(':').filter_map(|p| p.parse::<f64>().ok()).fold(0.0, |acc, v| acc * 60.0 + v)
}

pub fn export_csv(gate: &FeatureGate, cards: &[Flashcard], deck: &str) -> FeatureResult<String> {
    if !gate.is_enabled(Feature::AnkiExport) {
        return Err(FeatureError::Locked(Feature::AnkiExport.key()));
    }
    let deck = if deck.trim().is_empty() { "Immersion" } else { deck.trim() };
    let mut out = String::from(HEADER);
    out.push('\n');
    for c in cards {
        let mut last = format!("[{}]", timestamp(c.timestamp_secs));
        if !c.series.is_empty() {
            last.push(' ');
            last.push_str(&html_escape(&c.series));
        }
        let back = [html_escape(&c.reading), html_escape(&c.meaning), html_escape(&c.sentence), last].join("<br>");
        let mut tags = vec!["immersion".to_string()];
        if let Some(l) = c.jlpt {
            tags.push(format!("jlpt::N{l}"));
        }
        tags.extend(c.tags.iter().filter(|t| *t != "immersion" && !t.starts_with("jlpt::")).cloned());
        if !c.series.is_empty() {
            tags.push(c.series.split_whitespace().collect::<Vec<_>>().join("_"));
        }
        out.push_str(&[csv_field(&html_escape(&c.word)), csv_field(&back), csv_field(&tags.join(" ")), csv_field(deck)].join(","));
        out.push('\n');
    }
    Ok(out)
}

/// RFC 4180 parser (quoted fields, doubled quotes, newlines inside quotes).
fn parse_records(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field) = (Vec::new(), Vec::new(), String::new());
    let (mut quoted, mut chars) = (false, text.trim_start_matches('\u{feff}').chars().peekable());
    while let Some(ch) = chars.next() {
        match (quoted, ch) {
            (true, '"') if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            (true, '"') => quoted = false,
            (true, c) => field.push(c),
            (false, '"') => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (false, c) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.into_iter().filter(|r| !(r.len() == 1 && r[0].is_empty())).collect()
}


// ---------------------------------------------------------------- free: raw backup

pub const BACKUP_HEADER: &str = "word,reading,meaning,sentence,series,timestamp,jlpt,tags";

/// Raw CSV of the flashcards. Never gated.
pub fn backup_csv(cards: &[Flashcard]) -> String {
    let mut out = String::from(BACKUP_HEADER);
    out.push('\n');
    for c in cards {
        out.push_str(
            &[
                csv_field(&c.word),
                csv_field(&c.reading),
                csv_field(&c.meaning),
                csv_field(&c.sentence),
                csv_field(&c.series),
                c.timestamp_secs.to_string(),
                c.jlpt.map(|l| l.to_string()).unwrap_or_default(),
                csv_field(&c.tags.join(" ")),
            ]
            .join(","),
        );
        out.push('\n');
    }
    out
}

/// Reads a raw backup CSV written by [`backup_csv`]. Never gated.
pub fn restore_csv(text: &str) -> FeatureResult<Vec<Flashcard>> {
    let mut rows = parse_records(text);
    if rows.first().is_some_and(|r| r.first().map(String::as_str) == Some("word")) {
        rows.remove(0);
    }
    rows.into_iter()
        .enumerate()
        .map(|(i, r)| {
            if r.len() < 6 || r[0].trim().is_empty() {
                return Err(FeatureError::Invalid(format!("backup row {} is not valid (need word … timestamp)", i + 1)));
            }
            Ok(Flashcard {
                id: 0,
                profile_id: 0,
                word: r[0].clone(),
                reading: r[1].clone(),
                meaning: r[2].clone(),
                sentence: r[3].clone(),
                series: r[4].clone(),
                timestamp_secs: r[5].parse().unwrap_or(0.0),
                jlpt: r.get(6).and_then(|v| v.parse().ok()),
                tags: r.get(7).map(|t| t.split_whitespace().map(String::from).collect()).unwrap_or_default(),
            })
        })
        .collect()
}

/// Neutral JSON: `{"format":"immersion-flashcards","version":1,"cards":[{word,reading,meaning,
/// sentence,timestamp_secs,series,jlpt,tags}]}`. Never gated.
pub fn export_json(cards: &[Flashcard]) -> String {
    let cards: Vec<serde_json::Value> = cards
        .iter()
        .map(|c| {
            serde_json::json!({
                "word": c.word, "reading": c.reading, "meaning": c.meaning, "sentence": c.sentence,
                "timestamp_secs": c.timestamp_secs, "series": c.series, "jlpt": c.jlpt, "tags": c.tags,
            })
        })
        .collect();
    serde_json::to_string_pretty(&serde_json::json!({ "format": "immersion-flashcards", "version": 1, "cards": cards }))
        .unwrap_or_default()
}

pub fn import_json(text: &str) -> FeatureResult<Vec<Flashcard>> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| FeatureError::Invalid(format!("not valid JSON: {e}")))?;
    if v["format"] != "immersion-flashcards" {
        return Err(FeatureError::Invalid("not an immersion-flashcards file".into()));
    }
    serde_json::from_value(v["cards"].clone()).map_err(|e| FeatureError::Invalid(format!("invalid cards: {e}")))
}

/// Restores a backup in either free format (JSON if it starts with `{`, CSV otherwise).
pub fn restore(text: &str) -> FeatureResult<Vec<Flashcard>> {
    if text.trim_start_matches('\u{feff}').trim_start().starts_with('{') {
        import_json(text)
    } else {
        restore_csv(text)
    }
}

// ---------------------------------------------------------------- Supporter: enriched Anki import

/// Which CSV column holds what (0-based). `word` is required.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ColumnMapping {
    pub word: usize,
    pub reading: Option<usize>,
    pub meaning: Option<usize>,
    pub sentence: Option<usize>,
    pub series: Option<usize>,
    pub tags: Option<usize>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ImportOptions {
    /// `None` = the layout written by [`export_csv`].
    #[serde(default)]
    pub mapping: Option<ColumnMapping>,
    /// Skip a card whose (word, sentence) already exists.
    #[serde(default)]
    pub skip_duplicates: bool,
    /// The file has a header row.
    #[serde(default = "yes")]
    pub has_header: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ImportReport {
    pub cards: Vec<Flashcard>,
    pub duplicates_skipped: usize,
}

fn dup_key(word: &str, sentence: &str) -> String {
    format!("{}\u{1f}{}", word.trim(), sentence.trim())
}

/// Enriched import: custom column mapping, merge with `existing`, duplicates, tags preserved.
pub fn import_anki_csv(gate: &FeatureGate, text: &str, existing: &[Flashcard], opts: &ImportOptions) -> FeatureResult<ImportReport> {
    if !gate.is_enabled(Feature::AnkiExport) {
        return Err(FeatureError::Locked(Feature::AnkiExport.key()));
    }
    let mut rows = parse_records(text);
    if opts.has_header && !rows.is_empty() {
        rows.remove(0);
    }
    let mut seen: std::collections::HashSet<String> = existing.iter().map(|c| dup_key(&c.word, &c.sentence)).collect();
    let (mut cards, mut duplicates_skipped) = (Vec::new(), 0);
    for r in rows {
        let col = |i: Option<usize>| i.and_then(|i| r.get(i)).cloned().unwrap_or_default();
        let mut c = match &opts.mapping {
            Some(m) => {
                if m.word >= r.len() || r[m.word].trim().is_empty() {
                    return Err(FeatureError::Invalid(format!("invalid row (no word in column {}): {r:?}", m.word)));
                }
                Flashcard {
                    word: r[m.word].clone(),
                    reading: col(m.reading),
                    meaning: col(m.meaning),
                    sentence: col(m.sentence),
                    series: col(m.series),
                    tags: col(m.tags).split_whitespace().map(String::from).collect(),
                    ..blank()
                }
            }
            None => from_anki_layout(&r)?,
        };
        if let Some(l) = c.tags.iter().find_map(|t| t.strip_prefix("jlpt::N")?.parse::<u8>().ok()) {
            c.jlpt = Some(l);
        }
        let key = dup_key(&c.word, &c.sentence);
        if opts.skip_duplicates && seen.contains(&key) {
            duplicates_skipped += 1;
            continue;
        }
        seen.insert(key);
        cards.push(c);
    }
    Ok(ImportReport { cards, duplicates_skipped })
}

fn blank() -> Flashcard {
    Flashcard { id: 0, profile_id: 0, word: String::new(), reading: String::new(), meaning: String::new(), sentence: String::new(), timestamp_secs: 0.0, series: String::new(), jlpt: None, tags: Vec::new() }
}

/// The layout [`export_csv`] writes: `Front,Back(reading<br>meaning<br>sentence<br>[ts] series),Tags,Deck`.
fn from_anki_layout(r: &[String]) -> FeatureResult<Flashcard> {
    if r.len() < 2 || r[0].trim().is_empty() {
        return Err(FeatureError::Invalid(format!("invalid row (need at least Front and Back): {r:?}")));
    }
    let parts: Vec<&str> = r[1].split("<br>").collect();
    let get = |i: usize| parts.get(i).map(|s| html_unescape(s)).unwrap_or_default();
    let (mut timestamp_secs, mut series) = (0.0, String::new());
    if let Some(rest) = parts.get(3).and_then(|l| l.strip_prefix('[')) {
        if let Some((ts, s)) = rest.split_once(']') {
            timestamp_secs = parse_timestamp(ts);
            series = html_unescape(s.trim());
        }
    }
    let tags: Vec<String> = r.get(2).map(|t| t.split_whitespace().map(String::from).collect()).unwrap_or_default();
    let series_tag = series.split_whitespace().collect::<Vec<_>>().join("_");
    let kept = tags.into_iter().filter(|t| t != "immersion" && !t.starts_with("jlpt::") && *t != series_tag).collect();
    Ok(Flashcard { word: html_unescape(&r[0]), reading: get(0), meaning: get(1), sentence: get(2), timestamp_secs, series, tags: kept, ..blank() }
        .with_jlpt_from(r.get(2).map(String::as_str).unwrap_or("")))
}

impl Flashcard {
    fn with_jlpt_from(mut self, tags: &str) -> Self {
        self.jlpt = tags.split_whitespace().find_map(|x| x.strip_prefix("jlpt::N")?.parse::<u8>().ok());
        self
    }
}
