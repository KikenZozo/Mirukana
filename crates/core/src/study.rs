//! Study helpers that do not depend on the UI: subtitle parsing, WebVTT conversion and
//! bilingual pairing (Japanese + translation).

use serde::Serialize;

/// Subtitle files come in UTF-8, UTF-16 (BOM) or Shift-JIS: decode them all.
pub fn decode_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return encoding_rs::UTF_16LE.decode(bytes).0.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return encoding_rs::UTF_16BE.decode(bytes).0.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.trim_start_matches('\u{feff}').to_string();
    }
    encoding_rs::SHIFT_JIS.decode(bytes).0.into_owned()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

fn parse_ts(s: &str) -> Option<f64> {
    // 00:01:02,500 or 00:01:02.500 or 01:02.500
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [h, m, s] => (h.parse::<f64>().ok()?, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        [m, s] => (0.0, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        _ => return None,
    };
    Some(h * 3600.0 + m * 60.0 + sec)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SubFormat {
    Srt,
    Vtt,
    Ass,
}

/// Guesses the subtitle format from its content.
pub fn detect_format(input: &str) -> SubFormat {
    let t = input.trim_start_matches('\u{feff}').trim_start();
    if t.starts_with("[Script Info]") || t.contains("\n[Events]") || t.starts_with("[Events]") {
        SubFormat::Ass
    } else if t.starts_with("WEBVTT") {
        SubFormat::Vtt
    } else {
        SubFormat::Srt
    }
}

/// `H:MM:SS.cc` (ASS) → seconds.
fn parse_ass_ts(s: &str) -> Option<f64> {
    let mut it = s.trim().split(':');
    let (h, m, sec) = (it.next()?.parse::<f64>().ok()?, it.next()?.parse::<f64>().ok()?, it.next()?.parse::<f64>().ok()?);
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// Parses ASS/SSA `[Events]` into cues. **Only text and timing survive**: styles, colours, positioning, fades and karaoke
/// effects are dropped (override blocks `{…}` removed, `\N` becomes a line break, vector drawings are skipped).
pub fn parse_ass(input: &str) -> Vec<Cue> {
    let input = input.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let (mut in_events, mut columns): (bool, Vec<String>) = (false, Vec::new());
    let mut cues = Vec::new();
    for line in input.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_events = line.eq_ignore_ascii_case("[events]");
            continue;
        }
        if !in_events {
            continue;
        }
        if let Some(f) = line.strip_prefix("Format:") {
            columns = f.split(',').map(|c| c.trim().to_lowercase()).collect();
        } else if let Some(d) = line.strip_prefix("Dialogue:") {
            let n = columns.len().max(1);
            let fields: Vec<&str> = d.trim_start().splitn(n, ',').collect();
            let col = |name: &str| columns.iter().position(|c| c == name).and_then(|i| fields.get(i)).copied();
            let (Some(a), Some(b), Some(text)) = (col("start"), col("end"), col("text")) else { continue };
            let (Some(start), Some(end)) = (parse_ass_ts(a), parse_ass_ts(b)) else { continue };
            if text.contains("\\p1") || text.contains("\\p2") {
                continue; // vector drawing, not text
            }
            let text = text.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ");
            let text = text.lines().map(strip_tags).map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
            if !text.is_empty() && end > start {
                cues.push(Cue { start, end, text });
            }
        }
    }
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

/// A WebVTT document ready for a `<track>`, with what was lost on the way.
#[derive(Debug, Clone, Serialize)]
pub struct VttConversion {
    pub vtt: String,
    pub format: SubFormat,
    /// True when information (ASS styles, colours, positions, karaoke) was dropped.
    pub lossy: bool,
    pub cues: usize,
}

/// Any supported subtitle text (SRT, VTT, ASS/SSA) → WebVTT. For ASS only text and timing are kept.
pub fn subtitles_to_vtt(input: &str) -> VttConversion {
    let format = detect_format(input);
    let cues = parse_subtitles(input);
    VttConversion { vtt: to_webvtt(&cues), format, lossy: format == SubFormat::Ass, cues: cues.len() }
}

/// Parses SRT, WebVTT or ASS/SSA text into cues (tags removed, bad blocks skipped).
pub fn parse_subtitles(input: &str) -> Vec<Cue> {
    if detect_format(input) == SubFormat::Ass {
        return parse_ass(input);
    }
    let input = input.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut cues = Vec::new();
    for block in input.split("\n\n") {
        let lines: Vec<&str> = block.lines().collect();
        let Some(pos) = lines.iter().position(|l| l.contains("-->")) else { continue };
        let mut it = lines[pos].split("-->");
        let (Some(a), Some(b)) = (it.next(), it.next()) else { continue };
        let b = b.split_whitespace().next().unwrap_or("");
        let (Some(start), Some(end)) = (parse_ts(a), parse_ts(b)) else { continue };
        let text = lines[pos + 1..]
            .iter()
            .map(|l| strip_tags(l))
            .filter(|l| !l.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() && end > start {
            cues.push(Cue { start, end, text });
        }
    }
    cues
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '<' | '{' => depth += 1,
            '>' | '}' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// SRT/VTT text → a WebVTT document a `<track>` element can load.
pub fn to_webvtt(cues: &[Cue]) -> String {
    fn ts(t: f64) -> String {
        let ms = (t * 1000.0).round() as u64;
        format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, (ms / 60_000) % 60, (ms / 1000) % 60, ms % 1000)
    }
    let mut out = String::from("WEBVTT\n\n");
    for c in cues {
        out.push_str(&format!("{} --> {}\n{}\n\n", ts(c.start), ts(c.end), c.text));
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BilingualCue {
    pub start: f64,
    pub end: f64,
    pub primary: String,
    pub secondary: Option<String>,
}

/// Pairs each primary cue with the secondary cues that overlap it most (≥ 30 % of the primary).
pub fn pair_bilingual(primary: &[Cue], secondary: &[Cue]) -> Vec<BilingualCue> {
    primary
        .iter()
        .map(|p| {
            let dur = (p.end - p.start).max(0.001);
            let texts: Vec<&str> = secondary
                .iter()
                .filter(|s| (s.end.min(p.end) - s.start.max(p.start)) / dur >= 0.3)
                .map(|s| s.text.as_str())
                .collect();
            BilingualCue {
                start: p.start,
                end: p.end,
                primary: p.text.clone(),
                secondary: (!texts.is_empty()).then(|| texts.join(" ")),
            }
        })
        .collect()
}
