//! Official subtitles: mpv paints the subtitle file exactly as authored (ASS styles, fonts, positions) and Mirukana only adds
//! invisible click boxes on the words. Where mpv paints each line is measured by a hidden second libmpv (`mirukana-sub-probe`).
//!
//! This module is the glue that has no window in it: which job the probe is running, the boxes it brought back, and the mapping from
//! the words of a line (tokens) to rectangles on the video.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{Pos2, Rect};
use mirukana_jp_core::JpToken;
use mirukana_sub_engine::{SubtitleTrack, decode_subtitle_bytes};
use mirukana_sub_probe::{LineInk, NRect, ProbeCue, ProbeJob, ProbeWorker, SubLook, char_boxes};

/// Source file, line count, aspect ×100, video size, look.
type JobKey = (PathBuf, usize, i32, (u32, u32), SubLook);

#[derive(Default)]
pub struct Official {
    worker: Option<ProbeWorker>,
    /// What the running job measures: the subtitle file, how many lines it has and the picture aspect (×100).
    key: Option<JobKey>,
    job: u64,
    boxes: HashMap<usize, Option<LineInk>>,
    /// The delay last given to mpv.
    pub applied_delay: f64,
    /// The utf-8 copy of the subtitle file that mpv was given.
    pub mpv_file: Option<PathBuf>,
    pub error: Option<String>,
    /// Frames to wait before putting the track back after something deselected it.
    pub sid_retry_in: u32,
}

impl Official {
    pub fn reset(&mut self) {
        self.key = None;
        self.boxes.clear();
        self.mpv_file = None;
        self.error = None;
    }

    /// Starts (or keeps) the measurement of `track`, whose file is `source`. Returns the UTF-8 copy that mpv must load when the job is
    /// new (the caller adds it as a subtitle track), `None` when nothing changed.
    pub fn ensure(&mut self, track: &SubtitleTrack, source: &Path, aspect: f32, video_size: (u32, u32), look: SubLook, cache_dir: &Path) -> Option<PathBuf> {
        if aspect < 0.3 || track.cues.is_empty() {
            return None;
        }
        let key = (source.to_path_buf(), track.cues.len(), (aspect * 100.0).round() as i32, video_size, look);
        if self.key.as_ref() == Some(&key) {
            return None;
        }
        let copy = match utf8_copy(source, cache_dir) {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e);
                self.key = Some(key);
                return None;
            }
        };
        log::info!("official subtitles: measuring {} lines of {}", track.cues.len(), source.display());
        let worker = self.worker.get_or_insert_with(ProbeWorker::spawn);
        let cues = track
            .cues
            .iter()
            .enumerate()
            .map(|(i, c)| ProbeCue { idx: i, time: c.start_sec + ((c.end_sec - c.start_sec) * 0.5).clamp(0.05, 0.4), text: c.text.clone() })
            .collect();
        self.job = worker.start(ProbeJob { sub_file: copy.clone(), aspect, video_size, look, cues });
        self.boxes.clear();
        self.error = None;
        self.key = Some(key);
        self.mpv_file = Some(copy.clone());
        Some(copy)
    }

    /// Tells the worker which line the viewer is on and collects what it has measured.
    pub fn tick(&mut self, playhead_cue: Option<usize>) {
        let Some(w) = &self.worker else { return };
        if let Some(i) = playhead_cue {
            w.focus(i);
        }
        for r in w.poll() {
            match r {
                Ok(m) if m.job == self.job => {
                    self.boxes.insert(m.idx, m.ink);
                }
                Ok(_) => {}
                Err(e) => self.error = Some(e),
            }
        }
    }

    /// `Some(None)`: measured, nothing drawn. `None`: not measured yet.
    pub fn ink(&self, cue_idx: usize) -> Option<&Option<LineInk>> {
        self.boxes.get(&cue_idx)
    }
}

/// A UTF-8 copy of a subtitle file (mpv/libass read UTF-8; the files found online come in UTF-16 or Shift-JIS too).
fn utf8_copy(source: &Path, cache_dir: &Path) -> Result<PathBuf, String> {
    let bytes = std::fs::read(source).map_err(|e| format!("reading {}: {e}", source.display()))?;
    let text = decode_subtitle_bytes(&bytes);
    let ext = source.extension().and_then(|e| e.to_str()).unwrap_or("srt").to_ascii_lowercase();
    let ext = if matches!(ext.as_str(), "ass" | "ssa" | "srt" | "vtt") { ext } else { "srt".to_string() };
    // the name depends on the content, so a changed file is never served from an old copy
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    std::fs::create_dir_all(cache_dir).map_err(|e| format!("creating {}: {e}", cache_dir.display()))?;
    let out = cache_dir.join(format!("official_{h:016x}.{ext}"));
    if !out.exists() {
        std::fs::write(&out, text.as_bytes()).map_err(|e| format!("writing {}: {e}", out.display()))?;
    }
    Ok(out)
}

/// Where the picture is inside the stage once mpv has fitted it (same rule as mpv: centred, aspect kept, no zoom).
pub fn video_rect(stage: Rect, aspect: f32) -> Rect {
    if aspect <= 0.0 || stage.width() <= 0.0 || stage.height() <= 0.0 {
        return stage;
    }
    let stage_aspect = stage.width() / stage.height();
    if stage_aspect > aspect {
        let w = stage.height() * aspect;
        Rect::from_center_size(stage.center(), eframe::egui::vec2(w, stage.height()))
    } else {
        let h = stage.width() / aspect;
        Rect::from_center_size(stage.center(), eframe::egui::vec2(stage.width(), h))
    }
}

fn to_screen(n: NRect, video: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(video.min.x + n.x0 * video.width(), video.min.y + n.y0 * video.height()),
        Pos2::new(video.min.x + n.x1 * video.width(), video.min.y + n.y1 * video.height()),
    )
}

/// One screen rectangle per clickable token: the union of the boxes of the characters the token covers.
/// `text` is the line as the tokens were made from it. A token whose characters are not found is skipped.
pub fn token_rects(text: &str, tokens: &[JpToken], ink: &LineInk, video: Rect) -> Vec<(usize, Rect)> {
    let chars: Vec<char> = text.chars().collect();
    let boxes: HashMap<usize, NRect> = char_boxes(text, ink).into_iter().collect();
    let mut cursor = 0usize;
    let mut out = Vec::new();
    for (ti, tok) in tokens.iter().enumerate() {
        let surf: Vec<char> = tok.surface.chars().collect();
        if surf.is_empty() {
            continue;
        }
        // the next occurrence of the surface at or after the cursor (a token never reorders the text)
        let Some(start) = (cursor..chars.len()).find(|&i| chars[i..].starts_with(&surf)) else { continue };
        cursor = start + surf.len();
        if !tok.is_clickable() {
            continue;
        }
        let mut rect: Option<NRect> = None;
        let mut first_row_top: Option<f32> = None;
        for i in start..cursor {
            let Some(b) = boxes.get(&i) else { continue };
            // a token cut by a line break keeps its first row only
            if first_row_top.is_some_and(|y| (b.y0 - y).abs() > 0.5 * b.height()) {
                break;
            }
            first_row_top.get_or_insert(b.y0);
            rect = Some(match rect {
                None => *b,
                Some(r) => NRect { x0: r.x0.min(b.x0), y0: r.y0.min(b.y0), x1: r.x1.max(b.x1), y1: r.y1.max(b.y1) },
            });
        }
        if let Some(r) = rect {
            out.push((ti, to_screen(r, video)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirukana_jp_core::PartOfSpeech;

    fn tok(surface: &str, pos: PartOfSpeech) -> JpToken {
        JpToken {
            surface: surface.into(),
            base_form: surface.into(),
            reading_hira: String::new(),
            pos,
            pos_detail: String::new(),
            ruby_spans: Vec::new(),
            parts: Vec::new(),
        }
    }

    fn one_row(x0: f32, x1: f32) -> LineInk {
        LineInk { rows: vec![NRect { x0, y0: 0.8, x1, y1: 0.9 }] }
    }

    #[test]
    fn the_video_is_centred_and_keeps_its_aspect() {
        let stage = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1000.0, 400.0));
        let v = video_rect(stage, 16.0 / 9.0);
        assert!((v.height() - 400.0).abs() < 0.01 && (v.width() - 711.11).abs() < 0.1 && (v.center().x - 500.0).abs() < 0.01);
        let tall = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(800.0, 800.0));
        let v = video_rect(tall, 16.0 / 9.0);
        assert!((v.width() - 800.0).abs() < 0.01 && (v.height() - 450.0).abs() < 0.1 && (v.center().y - 400.0).abs() < 0.01);
    }

    #[test]
    fn tokens_get_the_share_of_the_row_their_characters_cover() {
        let video = Rect::from_min_max(Pos2::new(100.0, 50.0), Pos2::new(1100.0, 600.0)); // 1000 × 550
        let tokens = vec![tok("今日", PartOfSpeech::Noun), tok("は", PartOfSpeech::Particle), tok("天気", PartOfSpeech::Noun), tok("。", PartOfSpeech::Symbol)];
        let r = token_rects("今日は天気。", &tokens, &one_row(0.2, 0.8), video);
        assert_eq!(r.len(), 3, "the punctuation is not clickable");
        // 6 full-width characters over 600 px: 100 px each, starting at x = 100 + 0.2 * 1000
        assert!((r[0].1.min.x - 300.0).abs() < 0.5 && (r[0].1.max.x - 500.0).abs() < 0.5, "{:?}", r[0].1);
        assert!((r[1].1.min.x - 500.0).abs() < 0.5 && (r[1].1.max.x - 600.0).abs() < 0.5);
        assert!((r[2].1.min.x - 600.0).abs() < 0.5 && (r[2].1.max.x - 800.0).abs() < 0.5);
        assert!((r[0].1.min.y - (50.0 + 0.8 * 550.0)).abs() < 0.5);
    }

    #[test]
    fn a_token_is_found_after_the_previous_one_even_when_the_text_repeats() {
        let video = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1000.0, 1000.0));
        let tokens = vec![tok("猫", PartOfSpeech::Noun), tok("と", PartOfSpeech::Particle), tok("猫", PartOfSpeech::Noun)];
        let r = token_rects("猫と猫", &tokens, &one_row(0.0, 0.3), video);
        assert_eq!(r.len(), 3);
        assert!(r[2].1.min.x > r[0].1.min.x + 150.0);
    }

    #[test]
    fn a_token_missing_from_the_text_is_skipped_and_the_rest_still_work() {
        let video = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1000.0, 1000.0));
        let tokens = vec![tok("無い", PartOfSpeech::Noun), tok("猫", PartOfSpeech::Noun)];
        let r = token_rects("猫", &tokens, &one_row(0.4, 0.5), video);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].0, 1);
    }

    #[test]
    fn a_two_row_line_puts_each_token_on_its_row() {
        let video = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1000.0, 1000.0));
        let ink = LineInk { rows: vec![NRect { x0: 0.3, y0: 0.7, x1: 0.7, y1: 0.78 }, NRect { x0: 0.4, y0: 0.8, x1: 0.6, y1: 0.88 }] };
        let tokens = vec![tok("四文字です", PartOfSpeech::Noun), tok("二行", PartOfSpeech::Noun)];
        let r = token_rects("四文字です\n二行", &tokens, &ink, video);
        assert_eq!(r.len(), 2);
        assert!(r[0].1.max.y < r[1].1.min.y + 1.0);
        assert!((r[1].1.min.x - 400.0).abs() < 1.0);
    }
}
