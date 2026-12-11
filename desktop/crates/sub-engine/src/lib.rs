use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub mod online;
pub mod sync;
pub mod translate;

/// Une réplique de sous-titre avec son intervalle temporel en secondes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub index: usize,
    pub start_sec: f64,
    pub end_sec: f64,
    pub speaker: Option<String>,
    pub text: String,
}

impl SubtitleCue {
    pub fn contains(&self, t_sec: f64) -> bool {
        t_sec >= self.start_sec && t_sec <= self.end_sec
    }

    pub fn format_timestamp(&self) -> String {
        format_time(self.start_sec)
    }
}

pub fn format_time(sec: f64) -> String {
    let s = sec.max(0.0);
    let total_secs = s.floor() as u64;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours:02}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// Décode proprement les fichiers de sous-titres japonais/internationaux :
/// UTF-8, UTF-16LE, UTF-16BE ou Shift-JIS (très fréquent sur Kitsunekko / fansubs JP).
pub fn decode_subtitle_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(utf8) = std::str::from_utf8(stripped) {
        return utf8.to_string();
    }
    let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(stripped);
    cow.into_owned()
}

/// Piste complète de sous-titres triée chronologiquement.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub title: String,
    pub cues: Vec<SubtitleCue>,
    /// Décalage temporel manuel en secondes (ex: +0.5s ou -0.3s).
    pub offset_sec: f64,
    pub is_demo: bool,
    pub is_external: bool,
}

impl SubtitleTrack {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let bytes =
            fs::read(path).with_context(|| format!("Failed to read {:?}", path.display()))?;
        let content = decode_subtitle_bytes(&bytes);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Subtitles")
            .to_string();

        let mut cues = match ext.as_str() {
            "ass" | "ssa" => parse_ass(&content)?,
            "srt" | "vtt" => parse_srt_or_vtt(&content)?,
            _ => {
                if content.contains("[Events]") || content.contains("Dialogue:") {
                    parse_ass(&content)?
                } else {
                    parse_srt_or_vtt(&content)?
                }
            }
        };

        normalize_cues(&mut cues);
        Ok(Self {
            title,
            cues,
            offset_sec: 0.0,
            is_demo: false,
            is_external: true,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    /// Retourne l'index de la réplique active à `video_time_sec`.
    pub fn active_index_at(&self, video_time_sec: f64) -> Option<usize> {
        let t = video_time_sec - self.offset_sec;
        self.cues.iter().position(|c| c.contains(t))
    }

    pub fn active_cue_at(&self, video_time_sec: f64) -> Option<&SubtitleCue> {
        let idx = self.active_index_at(video_time_sec)?;
        self.cues.get(idx)
    }

    /// Index de la réplique précédente (pour la touche `A` / `←`).
    pub fn prev_index_at(&self, video_time_sec: f64) -> Option<usize> {
        if self.cues.is_empty() {
            return None;
        }
        let t = video_time_sec - self.offset_sec;
        if let Some(cur) = self.active_index_at(video_time_sec) {
            return Some(cur.saturating_sub(1));
        }
        self.cues
            .iter()
            .rposition(|c| c.start_sec < t - 0.15)
            .or(Some(0))
    }

    /// Index de la réplique suivante (pour la touche `D` / `→`).
    pub fn next_index_at(&self, video_time_sec: f64) -> Option<usize> {
        if self.cues.is_empty() {
            return None;
        }
        let t = video_time_sec - self.offset_sec;
        if let Some(cur) = self.active_index_at(video_time_sec) {
            return (cur + 1 < self.cues.len()).then_some(cur + 1);
        }
        self.cues.iter().position(|c| c.start_sec > t)
    }

    /// Temps vidéo réel auquel démarrer pour lire la réplique `idx`.
    pub fn cue_video_start(&self, idx: usize) -> Option<f64> {
        self.cues
            .get(idx)
            .map(|c| (c.start_sec + self.offset_sec).max(0.0))
    }

    /// Trouve la traduction correspondant le mieux à un intervalle `[start_sec, end_sec]`.
    pub fn matching_text_for_range(&self, start_sec: f64, end_sec: f64) -> Option<String> {
        let s = start_sec - self.offset_sec;
        let e = end_sec - self.offset_sec;
        let mut matched: Vec<&str> = Vec::new();

        for cue in &self.cues {
            let overlap = cue.end_sec.min(e) - cue.start_sec.max(s);
            if overlap > 0.12 {
                matched.push(cue.text.as_str());
            }
        }

        if matched.is_empty() {
            None
        } else {
            Some(matched.join(" "))
        }
    }

    /// Insère ou prolonge à la volée une réplique lue depuis une piste embarquée `.mkv` (`libmpv`).
    pub fn upsert_live_cue(
        &mut self,
        start_sec: Option<f64>,
        end_sec: Option<f64>,
        fallback_now: f64,
        raw_text: &str,
    ) {
        let clean = strip_subtitle_tags(raw_text);
        if clean.is_empty() {
            return;
        }

        let s = start_sec.unwrap_or(fallback_now).max(0.0);
        let e = end_sec
            .filter(|&end| end > s + 0.05)
            .unwrap_or(fallback_now + 2.5);

        // Si la même réplique est déjà présente autour de cet instant, on met juste à jour sa fin
        if let Some(existing) = self
            .cues
            .iter_mut()
            .find(|c| c.text == clean && (c.start_sec - s).abs() < 4.0)
        {
            existing.end_sec = existing.end_sec.max(e);
            return;
        }

        let index = self.cues.len();
        self.cues.push(SubtitleCue {
            index,
            start_sec: s,
            end_sec: e,
            speaker: None,
            text: clean,
        });
        normalize_cues(&mut self.cues);
    }
}

fn normalize_cues(cues: &mut Vec<SubtitleCue>) {
    cues.retain(|c| !c.text.trim().is_empty() && c.end_sec > c.start_sec);
    cues.sort_by(|a, b| {
        a.start_sec
            .partial_cmp(&b.start_sec)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut deduped: Vec<SubtitleCue> = Vec::with_capacity(cues.len());
    for cue in cues.drain(..) {
        if let Some(prev) = deduped.last_mut()
            && prev.text == cue.text
            && (cue.start_sec - prev.end_sec).abs() < 0.20
        {
            prev.end_sec = prev.end_sec.max(cue.end_sec);
            continue;
        }
        deduped.push(cue);
    }
    for (i, c) in deduped.iter_mut().enumerate() {
        c.index = i;
    }
    *cues = deduped;
}

/// Nettoie les balises ASS `{\...}` et HTML `<i>...</i>`, et ignore les dessins vectoriels ASS (`\p1`).
pub fn strip_subtitle_tags(raw: &str) -> String {
    // Détecter tout bloc ASS contenant une commande de dessin vectoriel `\p1`..`\p9`
    let mut rest = raw;
    while let Some(start) = rest.find('{') {
        if let Some(end) = rest[start..].find('}') {
            let tag_block = &rest[start + 1..start + end];
            for p_cmd in ["\\p1", "\\p2", "\\p3", "\\p4"] {
                if tag_block.contains(p_cmd) {
                    return String::new();
                }
            }
            rest = &rest[start + end + 1..];
        } else {
            break;
        }
    }

    let replaced = raw
        .replace("\\N", "\n")
        .replace("\\n", "\n")
        .replace("\\h", " ");

    let mut out = String::with_capacity(replaced.len());
    let mut in_brace = false;
    let mut in_angle = false;

    for ch in replaced.chars() {
        match ch {
            '{' => in_brace = true,
            '}' if in_brace => in_brace = false,
            '<' => in_angle = true,
            '>' if in_angle => in_angle = false,
            _ if !in_brace && !in_angle => out.push(ch),
            _ => {}
        }
    }

    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parser `.srt` / `.vtt` robuste ligne par ligne (supporte les lignes vides avec espaces,
/// les fins de ligne `\r\n`/`\r`/`\n` et l'absence de numéros d'index).
pub fn parse_srt_or_vtt(input: &str) -> Result<Vec<SubtitleCue>> {
    let normalized = input
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");

    let lines: Vec<&str> = normalized.lines().collect();
    let mut cues = Vec::new();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i].trim();
        if line.is_empty() || line.starts_with("WEBVTT") || line.starts_with("NOTE") {
            i += 1;
            continue;
        }

        // Chercher une ligne contenant `-->`
        let timing_line = if line.contains("-->") {
            line
        } else if i + 1 < lines.len() && lines[i + 1].contains("-->") {
            i += 1;
            lines[i].trim()
        } else {
            i += 1;
            continue;
        };

        i += 1; // Avancer sur les lignes de texte de la réplique

        let Some((start_str, end_rest)) = timing_line.split_once("-->") else {
            continue;
        };
        let end_str = end_rest
            .split_whitespace()
            .next()
            .unwrap_or(end_rest.trim());

        let Ok(start_sec) = parse_timestamp(start_str.trim()) else {
            continue;
        };
        let Ok(end_sec) = parse_timestamp(end_str.trim()) else {
            continue;
        };

        let mut text_lines = Vec::new();
        while i < lines.len() {
            let tline = lines[i].trim();
            if tline.is_empty() {
                break;
            }
            // Si un fichier malformé enchaîne directement sur un index + `-->` sans ligne vide
            if tline.chars().all(|c| c.is_ascii_digit())
                && i + 1 < lines.len()
                && lines[i + 1].contains("-->")
            {
                break;
            }
            if tline.contains("-->") {
                break;
            }
            text_lines.push(tline);
            i += 1;
        }

        let text = strip_subtitle_tags(&text_lines.join("\n"));
        if !text.is_empty() {
            cues.push(SubtitleCue {
                index: cues.len(),
                start_sec,
                end_sec,
                speaker: None,
                text,
            });
        }
    }

    Ok(cues)
}

pub fn parse_ass(input: &str) -> Result<Vec<SubtitleCue>> {
    let cleaned = input.trim_start_matches('\u{feff}');
    let mut in_events = false;
    let mut start_col = 1usize;
    let mut end_col = 2usize;
    let mut name_col = Some(4usize);
    let mut text_col = 9usize;
    let mut total_cols = 10usize;
    let mut cues = Vec::new();

    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_events = trimmed.eq_ignore_ascii_case("[events]");
            continue;
        }
        if !in_events && !trimmed.starts_with("Dialogue:") {
            continue;
        }

        if let Some(fmt) = trimmed
            .strip_prefix("Format:")
            .or_else(|| trimmed.strip_prefix("format:"))
        {
            let cols: Vec<&str> = fmt.split(',').map(str::trim).collect();
            total_cols = cols.len().max(1);
            name_col = None;
            for (idx, col) in cols.iter().enumerate() {
                if col.eq_ignore_ascii_case("start") {
                    start_col = idx;
                } else if col.eq_ignore_ascii_case("end") {
                    end_col = idx;
                } else if col.eq_ignore_ascii_case("name") || col.eq_ignore_ascii_case("actor") {
                    name_col = Some(idx);
                } else if col.eq_ignore_ascii_case("text") {
                    text_col = idx;
                }
            }
            continue;
        }

        if let Some(rest) = trimmed
            .strip_prefix("Dialogue:")
            .or_else(|| trimmed.strip_prefix("dialogue:"))
        {
            let parts: Vec<&str> = rest.trim_start().splitn(total_cols, ',').collect();
            if parts.len() <= text_col || parts.len() <= end_col || parts.len() <= start_col {
                continue;
            }
            let Ok(start_sec) = parse_timestamp(parts[start_col].trim()) else {
                continue;
            };
            let Ok(end_sec) = parse_timestamp(parts[end_col].trim()) else {
                continue;
            };
            let speaker = name_col
                .and_then(|c| parts.get(c))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            let text = strip_subtitle_tags(parts[text_col]);
            if !text.is_empty() {
                cues.push(SubtitleCue {
                    index: cues.len(),
                    start_sec,
                    end_sec,
                    speaker,
                    text,
                });
            }
        }
    }

    Ok(cues)
}

fn parse_timestamp(ts: &str) -> Result<f64> {
    let normalized = ts.replace(',', ".");
    let parts: Vec<&str> = normalized.split(':').collect();
    match parts.as_slice() {
        [h, m, s] => {
            let hours: f64 = h.parse()?;
            let mins: f64 = m.parse()?;
            let secs: f64 = s.parse()?;
            Ok(hours * 3600.0 + mins * 60.0 + secs)
        }
        [m, s] => {
            let mins: f64 = m.parse()?;
            let secs: f64 = s.parse()?;
            Ok(mins * 60.0 + secs)
        }
        _ => bail!("Format de timestamp invalide : {ts}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_srt_with_spaces_on_blank_lines() {
        let srt = "1\r\n00:00:01,500 --> 00:00:04,200\r\n<i>今日はいい天気ですね。</i>\r\n   \r\n2\r\n00:00:05,000 --> 00:00:08,000\r\n本当だね！\r\n";
        let cues = parse_srt_or_vtt(srt).unwrap();
        assert_eq!(cues.len(), 2);
        assert!((cues[0].start_sec - 1.5).abs() < 1e-3);
        assert_eq!(cues[0].text, "今日はいい天気ですね。");
        assert_eq!(cues[1].text, "本当だね！");
    }

    #[test]
    fn test_decode_utf16le_srt() {
        let text = "1\n00:00:01,000 --> 00:00:03,000\n魔法の世界\n";
        let mut bytes = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let decoded = decode_subtitle_bytes(&bytes);
        let cues = parse_srt_or_vtt(&decoded).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "魔法の世界");
    }

    #[test]
    fn test_parse_ass() {
        let ass = "\
[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:01:02.50,0:01:05.00,Default,Frieren,0,0,0,,{\\fad(150,150)}魔法はイメージの世界だよ。\\Nそうでしょ？
";
        let cues = parse_ass(ass).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].speaker.as_deref(), Some("Frieren"));
        assert_eq!(cues[0].text, "魔法はイメージの世界だよ。\nそうでしょ？");
    }
}
