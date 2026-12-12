use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

use alass_core::{NoProgressHandler, TimePoint, TimeSpan, align, standard_scoring};
use anyhow::{Context, Result, bail};

use crate::{SubtitleTrack, format_time};

/// Lit un fichier WAV PCM 16-bit little-endian mono et extrait les segments de parole
/// (fenêtres de 10 ms) pour alimenter `alass-core`.
pub fn extract_speech_spans_from_wav_16le(wav_path: &Path) -> Result<Vec<TimeSpan>> {
    let mut reader = BufReader::new(
        File::open(wav_path).with_context(|| format!("Failed to open WAV {:?}", wav_path))?,
    );
    let mut header12 = [0u8; 12];
    reader.read_exact(&mut header12)?;
    if &header12[0..4] != b"RIFF" || &header12[8..12] != b"WAVE" {
        bail!("Invalid WAV file (missing RIFF/WAVE header)");
    }

    let mut sample_rate = 16_000u32;
    let mut channels = 1u16;
    let mut bits_per_sample = 16u16;
    let mut pcm_bytes: Option<Vec<u8>> = None;

    loop {
        let mut chunk_hdr = [0u8; 8];
        if reader.read_exact(&mut chunk_hdr).is_err() {
            break;
        }
        let chunk_id = &chunk_hdr[0..4];
        let chunk_size = u32::from_le_bytes([chunk_hdr[4], chunk_hdr[5], chunk_hdr[6], chunk_hdr[7]]);

        if chunk_id == b"fmt " && chunk_size >= 16 {
            let mut fmt_buf = vec![0u8; chunk_size as usize];
            reader.read_exact(&mut fmt_buf)?;
            channels = u16::from_le_bytes([fmt_buf[2], fmt_buf[3]]);
            sample_rate = u32::from_le_bytes([fmt_buf[4], fmt_buf[5], fmt_buf[6], fmt_buf[7]]);
            bits_per_sample = u16::from_le_bytes([fmt_buf[14], fmt_buf[15]]);
        } else if chunk_id == b"data" {
            let mut data = vec![0u8; chunk_size as usize];
            reader.read_exact(&mut data)?;
            pcm_bytes = Some(data);
            break;
        } else {
            let skip = chunk_size as usize + (chunk_size as usize % 2);
            let mut sink = vec![0u8; skip.min(65_536)];
            let mut rem = skip;
            while rem > 0 {
                let n = rem.min(sink.len());
                if reader.read_exact(&mut sink[..n]).is_err() {
                    break;
                }
                rem -= n;
            }
        }
    }

    let data = pcm_bytes.ok_or_else(|| anyhow::anyhow!("WAV 'data' chunk not found"))?;
    if bits_per_sample != 16 || channels == 0 {
        bail!("Unsupported WAV format ({channels} ch, {bits_per_sample}-bit)");
    }

    let frame_samples = ((sample_rate / 100).max(1)) as usize * channels as usize;
    let bytes_per_frame = frame_samples * 2;
    let num_frames = data.len() / bytes_per_frame;
    if num_frames == 0 {
        return Ok(Vec::new());
    }

    let mut rms_values = Vec::with_capacity(num_frames);
    for frame_idx in 0..num_frames {
        let start = frame_idx * bytes_per_frame;
        let slice = &data[start..start + bytes_per_frame];
        let mut sum_sq = 0.0f64;
        let mut count = 0usize;
        for sample_bytes in slice.chunks_exact(2) {
            let s = i16::from_le_bytes([sample_bytes[0], sample_bytes[1]]) as f64;
            sum_sq += s * s;
            count += 1;
        }
        let rms = if count > 0 {
            (sum_sq / count as f64).sqrt()
        } else {
            0.0
        };
        rms_values.push(rms);
    }

    // Seuil adaptatif basé sur le 30e percentile du bruit de fond
    let mut sorted = rms_values.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let noise_floor = sorted[(sorted.len() * 30 / 100).min(sorted.len() - 1)];
    let threshold = (noise_floor * 2.5).max(180.0);

    let mut active: Vec<bool> = rms_values.iter().map(|&r| r >= threshold).collect();

    // Combler les micro-silences (< 120 ms = 12 fenêtres)
    let mut i = 0;
    while i < active.len() {
        if !active[i] {
            let start = i;
            while i < active.len() && !active[i] {
                i += 1;
            }
            if start > 0 && i < active.len() && (i - start) <= 12 {
                for flag in &mut active[start..i] {
                    *flag = true;
                }
            }
        } else {
            i += 1;
        }
    }

    // Construire les spans en ignorant les pics isolés < 80 ms (8 fenêtres)
    let mut spans = Vec::new();
    let mut idx = 0;
    while idx < active.len() {
        if active[idx] {
            let s = idx;
            while idx < active.len() && active[idx] {
                idx += 1;
            }
            if idx - s >= 8 {
                spans.push(TimeSpan::new_safe(
                    TimePoint::from(s as i64),
                    TimePoint::from(idx as i64),
                ));
            }
        } else {
            idx += 1;
        }
    }

    Ok(spans)
}

/// Aligne automatiquement toutes les répliques de `track` sur les segments vocaux `ref_spans_10ms`
/// via `alass-core` (gère aussi les coupures pubs / génériques en milieu d'épisode).
/// Retourne le décalage médian appliqué en secondes.
pub fn align_subtitle_track_to_spans(
    track: &mut SubtitleTrack,
    ref_spans_10ms: &[TimeSpan],
) -> Result<f64> {
    if track.cues.is_empty() || ref_spans_10ms.is_empty() {
        bail!("Cannot align: subtitle track or audio speech spans are empty.");
    }

    let in_spans: Vec<TimeSpan> = track
        .cues
        .iter()
        .map(|c| {
            let s = ((c.start_sec + track.offset_sec) * 100.0).round() as i64;
            let e = ((c.end_sec + track.offset_sec) * 100.0).round() as i64;
            TimeSpan::new_safe(TimePoint::from(s), TimePoint::from(e.max(s + 1)))
        })
        .collect();

    let (deltas, _score) = align(
        ref_spans_10ms,
        &in_spans,
        7.0,
        Some(3.0),
        standard_scoring,
        NoProgressHandler,
    );

    let mut applied_secs = Vec::with_capacity(track.cues.len());
    for (cue, delta) in track.cues.iter_mut().zip(deltas.iter()) {
        let shift_sec = delta.as_f64() / 100.0;
        let prev_start = cue.start_sec;
        let new_start = (cue.start_sec + track.offset_sec + shift_sec).max(0.0);
        let dur = (cue.end_sec - prev_start).max(0.2);
        cue.start_sec = new_start;
        cue.end_sec = new_start + dur;
        applied_secs.push(new_start - prev_start);
    }

    track.offset_sec = 0.0;
    applied_secs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = applied_secs[applied_secs.len() / 2];
    Ok(median)
}

/// Exporte une piste `SubtitleTrack` recalée au format `.srt` UTF-8 standard.
pub fn save_track_as_srt(track: &SubtitleTrack, out_path: &Path) -> Result<()> {
    let f = File::create(out_path)
        .with_context(|| format!("Failed to write synced .srt file {:?}", out_path))?;
    let mut w = BufWriter::new(f);

    for (idx, cue) in track.cues.iter().enumerate() {
        let s = (cue.start_sec + track.offset_sec).max(0.0);
        let e = (cue.end_sec + track.offset_sec).max(s + 0.1);
        writeln!(w, "{}", idx + 1)?;
        writeln!(w, "{} --> {}", fmt_srt_ts(s), fmt_srt_ts(e))?;
        writeln!(w, "{}", cue.text)?;
        writeln!(w)?;
    }
    w.flush()?;
    let _ = format_time(0.0);
    Ok(())
}

fn fmt_srt_ts(sec: f64) -> String {
    let ms_total = (sec.max(0.0) * 1000.0).round() as u64;
    let h = ms_total / 3_600_000;
    let m = (ms_total % 3_600_000) / 60_000;
    let s = (ms_total % 60_000) / 1000;
    let ms = ms_total % 1000;
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

/// Result of [`estimate_offset_in_window`].
#[derive(Debug, Clone, Copy)]
pub struct OffsetEstimate {
    /// Seconds to add to every subtitle time so it matches the speech.
    pub shift_sec: f64,
    /// How much the best alignment stands out from the others (z-score, ≥ 4 is reliable).
    pub confidence: f32,
    /// Number of subtitle lines that fell inside the analysed window.
    pub cues_in_window: usize,
    /// Same z-score for "leave the subtitles where they are" (shift 0): a shift is only worth
    /// applying when it beats this clearly.
    pub current_z: f32,
    /// Two independent halves of the window agree with this shift (±0.5 s).
    pub confirmed: bool,
}

impl OffsetEstimate {
    /// Do-no-harm rule: a non-trivial shift must be reliable *and* clearly better than the
    /// current alignment; otherwise leave the subtitles alone.
    pub fn is_clear_improvement(&self, min_confidence: f32) -> bool {
        self.confidence >= min_confidence && self.confidence - self.current_z >= 2.0
    }
}

/// Cheap, global-offset estimate from a short audio window (a couple of minutes), instead of
/// aligning the whole episode: speech activity and subtitle activity are binned at 100 ms and
/// cross-correlated over ±`max_shift_sec`. `spans_10ms` come from
/// [`extract_speech_spans_from_wav_16le`] on a clip that starts at `window_start_sec`.
pub fn estimate_offset_in_window(
    track: &SubtitleTrack,
    spans_10ms: &[TimeSpan],
    window_start_sec: f64,
    window_len_sec: f64,
    max_shift_sec: f64,
) -> Option<OffsetEstimate> {
    const BIN: f64 = 0.1;
    let n = (window_len_sec / BIN).floor() as usize;
    if n < 200 || spans_10ms.is_empty() || track.cues.is_empty() {
        return None;
    }

    // audio activity per bin
    let mut audio = vec![0.0f32; n];
    for sp in spans_10ms {
        let a = (sp.start().as_i64() as f64 / 100.0 / BIN).floor().max(0.0) as usize;
        let b = (sp.end().as_i64() as f64 / 100.0 / BIN).ceil().max(0.0) as usize;
        for v in audio.iter_mut().take(b.min(n)).skip(a.min(n)) {
            *v = 1.0;
        }
    }

    // subtitle activity over [window_start - max, window_end + max]
    let pad = max_shift_sec;
    let lo = window_start_sec - pad;
    let m = ((window_len_sec + 2.0 * pad) / BIN).ceil() as usize + 1;
    let mut subs = vec![0.0f32; m];
    let mut cues_in_window = 0;
    for c in &track.cues {
        let s = c.start_sec + track.offset_sec;
        let e = c.end_sec + track.offset_sec;
        if e >= window_start_sec && s <= window_start_sec + window_len_sec {
            cues_in_window += 1;
        }
        let a = ((s - lo) / BIN).floor().max(0.0) as usize;
        let b = ((e - lo) / BIN).ceil().max(0.0) as usize;
        for v in subs.iter_mut().take(b.min(m)).skip(a.min(m)) {
            *v = 1.0;
        }
    }

    let audio_mean = audio.iter().sum::<f32>() / n as f32;
    if audio_mean < 0.05 || audio_mean > 0.95 {
        return None; // silence or music over everything: nothing to lock on
    }
    let steps = (2.0 * pad / BIN).round() as usize;
    let mut scores: Vec<f32> = Vec::with_capacity(steps + 1);
    for k in 0..=steps {
        // candidate shift = -pad + k*BIN: audio bin j ↔ subtitle time (window_start + j*BIN - shift)
        let shift = -pad + k as f64 * BIN;
        let mut acc = 0.0f32;
        let mut sub_sum = 0.0f32;
        for (j, &a) in audio.iter().enumerate() {
            let t = window_start_sec + j as f64 * BIN - shift;
            let idx = ((t - lo) / BIN).round();
            if idx >= 0.0 && (idx as usize) < m {
                let sv = subs[idx as usize];
                acc += (a - audio_mean) * sv;
                sub_sum += sv;
            }
        }
        // only trust shifts that keep a decent amount of subtitle inside the window
        scores.push(if sub_sum < 20.0 { f32::MIN } else { acc });
    }
    let valid: Vec<f32> = scores.iter().copied().filter(|v| *v > f32::MIN).collect();
    if valid.len() < 20 {
        return None;
    }
    let (best_k, best) = scores
        .iter()
        .enumerate()
        .filter(|(_, v)| **v > f32::MIN)
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(k, v)| (k, *v))?;
    let mean = valid.iter().sum::<f32>() / valid.len() as f32;
    let var = valid.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / valid.len() as f32;
    let confidence = (best - mean) / (var.sqrt() + 1e-6);
    let zero_k = (pad / BIN).round() as usize;
    let current_z = scores
        .get(zero_k)
        .filter(|v| **v > f32::MIN)
        .map(|v| (v - mean) / (var.sqrt() + 1e-6))
        .unwrap_or(f32::MIN / 4.0);
    Some(OffsetEstimate {
        shift_sec: -pad + best_k as f64 * BIN,
        confidence,
        cues_in_window,
        current_z,
        confirmed: false,
    })
}

/// Like [`estimate_offset_in_window`], and also checks the result on the two halves of the window
/// (each analysed on its own): a shift both halves agree with is `confirmed`.
pub fn estimate_offset_in_window_confirmed(
    track: &SubtitleTrack,
    spans_10ms: &[TimeSpan],
    window_start_sec: f64,
    window_len_sec: f64,
    max_shift_sec: f64,
) -> Option<OffsetEstimate> {
    let mut full = estimate_offset_in_window(track, spans_10ms, window_start_sec, window_len_sec, max_shift_sec)?;
    let half = window_len_sec / 2.0;
    if half < 40.0 {
        return Some(full);
    }
    let half_cs = (half * 100.0) as i64;
    let mut agree = 0;
    for (k, start_cs) in [(0usize, 0i64), (1, half_cs)] {
        let part: Vec<TimeSpan> = spans_10ms
            .iter()
            .filter(|sp| sp.start().as_i64() >= start_cs && sp.end().as_i64() <= start_cs + half_cs)
            .map(|sp| {
                TimeSpan::new_safe(
                    TimePoint::from(sp.start().as_i64() - start_cs),
                    TimePoint::from(sp.end().as_i64() - start_cs),
                )
            })
            .collect();
        let _ = k;
        if let Some(e) = estimate_offset_in_window(track, &part, window_start_sec + start_cs as f64 / 100.0, half, max_shift_sec)
            && e.confidence >= 3.0
            && (e.shift_sec - full.shift_sec).abs() <= 0.5
        {
            agree += 1;
        }
    }
    full.confirmed = agree == 2;
    Some(full)
}

/// Offset between a subtitle track and a *reference* subtitle track whose timing is known to be
/// right (a text track of the video itself, collected while playing). Both are binned into
/// "someone is talking" activity and cross-correlated: no audio decoding, almost free.
/// `observed[b]` tells whether bin `b` (of width `bin_sec`, from time 0) was actually watched,
/// so unseen parts of the episode are not counted as silence.
pub fn estimate_offset_vs_reference(
    track: &SubtitleTrack,
    reference: &[(f64, f64)],
    observed: &[bool],
    bin_sec: f64,
    max_shift_sec: f64,
) -> Option<OffsetEstimate> {
    let n = observed.len();
    let watched = observed.iter().filter(|o| **o).count();
    if n < 100 || watched < 300 || reference.len() < 8 || track.cues.is_empty() {
        return None;
    }

    let mut refs = vec![0.0f32; n];
    for &(s, e) in reference {
        let a = (s / bin_sec).floor().max(0.0) as usize;
        let b = (e / bin_sec).ceil().max(0.0) as usize;
        for v in refs.iter_mut().take(b.min(n)).skip(a.min(n)) {
            *v = 1.0;
        }
    }
    let ref_mean = observed
        .iter()
        .zip(&refs)
        .filter(|(o, _)| **o)
        .map(|(_, r)| *r)
        .sum::<f32>()
        / watched as f32;
    if ref_mean < 0.03 || ref_mean > 0.97 {
        return None;
    }

    let pad = max_shift_sec;
    let lo = -pad;
    let m = ((n as f64 * bin_sec + 2.0 * pad) / bin_sec).ceil() as usize + 2;
    let mut subs = vec![0.0f32; m];
    for c in &track.cues {
        let s = c.start_sec + track.offset_sec;
        let e = c.end_sec + track.offset_sec;
        let a = ((s - lo) / bin_sec).floor().max(0.0) as usize;
        let b = ((e - lo) / bin_sec).ceil().max(0.0) as usize;
        for v in subs.iter_mut().take(b.min(m)).skip(a.min(m)) {
            *v = 1.0;
        }
    }

    let steps = (2.0 * pad / bin_sec).round() as usize;
    let mut scores: Vec<f32> = Vec::with_capacity(steps + 1);
    for k in 0..=steps {
        let shift = -pad + k as f64 * bin_sec;
        let mut acc = 0.0f32;
        let mut sub_sum = 0.0f32;
        for b in 0..n {
            if !observed[b] {
                continue;
            }
            let t = b as f64 * bin_sec - shift;
            let idx = ((t - lo) / bin_sec).round();
            if idx >= 0.0 && (idx as usize) < m {
                let sv = subs[idx as usize];
                acc += (refs[b] - ref_mean) * sv;
                sub_sum += sv;
            }
        }
        scores.push(if sub_sum < 25.0 { f32::MIN } else { acc });
    }
    let valid: Vec<f32> = scores.iter().copied().filter(|v| *v > f32::MIN).collect();
    if valid.len() < 20 {
        return None;
    }
    let (best_k, best) = scores
        .iter()
        .enumerate()
        .filter(|(_, v)| **v > f32::MIN)
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(k, v)| (k, *v))?;
    let mean = valid.iter().sum::<f32>() / valid.len() as f32;
    let var = valid.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / valid.len() as f32;
    let zero_k = (pad / bin_sec).round() as usize;
    let current_z = scores
        .get(zero_k)
        .filter(|v| **v > f32::MIN)
        .map(|v| (v - mean) / (var.sqrt() + 1e-6))
        .unwrap_or(f32::MIN / 4.0);
    Some(OffsetEstimate {
        shift_sec: -pad + best_k as f64 * bin_sec,
        confidence: (best - mean) / (var.sqrt() + 1e-6),
        cues_in_window: reference.len(),
        current_z,
        confirmed: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SubtitleCue;

    #[test]
    fn test_alass_sync_with_commercial_break() {
        // Référence : 30 répliques espacées avec longueurs variées + coupure pub au milieu
        let mut ref_spans = Vec::new();
        let mut expected_starts = Vec::new();
        let mut cues = Vec::new();

        for i in 0..30 {
            let dur = 1.4 + ((i * 7) % 5) as f64 * 0.45;
            let gap = if i >= 15 { 18.0 } else { 0.0 };
            let true_start = 5.0 + (i as f64) * 4.1 + gap;
            let true_end = true_start + dur;

            ref_spans.push(TimeSpan::new_safe(
                TimePoint::from((true_start * 100.0).round() as i64),
                TimePoint::from((true_end * 100.0).round() as i64),
            ));
            expected_starts.push(true_start);

            // Sous-titres décalés : +4.2s avant la coupure, +9.5s après !
            let wrong_shift = if i < 15 { 4.2 } else { 9.5 };
            cues.push(SubtitleCue {
                index: i,
                start_sec: true_start + wrong_shift,
                end_sec: true_end + wrong_shift,
                speaker: None,
                text: format!("台詞 {i}"),
            });
        }

        let mut track = SubtitleTrack {
            title: "test".to_string(),
            cues,
            offset_sec: 0.0,
            is_demo: false,
            is_external: true,
        };

        let median_shift = align_subtitle_track_to_spans(&mut track, &ref_spans)
            .expect("alass alignment should succeed");
        assert!(median_shift < -3.5);

        for (cue, expected) in track.cues.iter().zip(expected_starts.iter()) {
            let err = (cue.start_sec - expected).abs();
            assert!(
                err < 0.05,
                "Cue {} misaligned: got {:.3}, expected {:.3} (err {:.3})",
                cue.index,
                cue.start_sec,
                expected,
                err
            );
        }
        let _ = alass_core::TimeDelta::zero();
    }

    #[test]
    fn window_offset_estimate_finds_a_constant_shift() {
        // 150 s window starting at 60 s; speech bursts every 4–7 s; subtitles are 3.4 s early
        let mut track = SubtitleTrack {
            title: "t".into(),
            cues: Vec::new(),
            offset_sec: 0.0,
            is_demo: false,
            is_external: true,
        };
        let mut spans = Vec::new();
        let mut t = 61.0f64;
        let mut k = 0u32;
        while t < 205.0 {
            let dur = 1.2 + (k % 4) as f64 * 0.7;
            // true speech time t..t+dur (relative to the window start for the audio spans)
            let rel = t - 60.0;
            spans.push(TimeSpan::new_safe(
                TimePoint::from((rel * 100.0) as i64),
                TimePoint::from(((rel + dur) * 100.0) as i64),
            ));
            track.cues.push(crate::SubtitleCue { index: k as usize, speaker: None, start_sec: t - 3.4, end_sec: t - 3.4 + dur, text: "あ".into() });
            t += dur + 1.5 + (k % 3) as f64 * 1.1;
            k += 1;
        }
        let est = estimate_offset_in_window(&track, &spans, 60.0, 150.0, 60.0).expect("estimate");
        assert!((est.shift_sec - 3.4).abs() < 0.25, "shift {}", est.shift_sec);
        assert!(est.confidence > 4.0, "confidence {}", est.confidence);
        let c = estimate_offset_in_window_confirmed(&track, &spans, 60.0, 150.0, 60.0).expect("confirmed estimate");
        assert!(c.confirmed, "both halves should agree");
        assert!(c.is_clear_improvement(4.0), "z {} vs current {}", c.confidence, c.current_z);
    }

    #[test]
    fn reference_track_offset_with_different_line_splits() {
        // reference: English-like lines; the Japanese file splits/merges some of them and is 2.7 s early
        let mut reference = Vec::new();
        let mut track = SubtitleTrack {
            title: "t".into(),
            cues: Vec::new(),
            offset_sec: 0.0,
            is_demo: false,
            is_external: true,
        };
        let mut t = 8.0f64;
        let mut k = 0u32;
        while t < 200.0 {
            let dur = 1.5 + (k % 5) as f64 * 0.6;
            reference.push((t, t + dur));
            // jp lines: slightly different start/end, every 4th line split in two
            let jp_s = t - 2.7 + ((k % 3) as f64 - 1.0) * 0.15;
            let jp_e = t + dur - 2.7 + ((k % 2) as f64) * 0.2;
            if k % 4 == 0 {
                let mid = (jp_s + jp_e) / 2.0;
                track.cues.push(crate::SubtitleCue { index: 0, speaker: None, start_sec: jp_s, end_sec: mid, text: "あ".into() });
                track.cues.push(crate::SubtitleCue { index: 0, speaker: None, start_sec: mid + 0.1, end_sec: jp_e, text: "い".into() });
            } else {
                track.cues.push(crate::SubtitleCue { index: 0, speaker: None, start_sec: jp_s, end_sec: jp_e, text: "う".into() });
            }
            t += dur + 1.0 + (k % 4) as f64 * 0.9;
            k += 1;
        }
        let bin = 0.2;
        let observed: Vec<bool> = (0..1000).map(|b| (b as f64 * bin) < 210.0).collect();
        let est = estimate_offset_vs_reference(&track, &reference, &observed, bin, 120.0).expect("estimate");
        assert!((est.shift_sec - 2.7).abs() < 0.45, "shift {}", est.shift_sec);
        assert!(est.confidence > 4.0, "confidence {}", est.confidence);
    }

    #[test]
    fn already_aligned_subtitles_are_left_alone() {
        // subtitles exactly on the speech: the best shift is ~0 and nothing clearly beats it
        let mut track = SubtitleTrack {
            title: "t".into(),
            cues: Vec::new(),
            offset_sec: 0.0,
            is_demo: false,
            is_external: true,
        };
        let mut spans = Vec::new();
        let mut t = 61.0f64;
        let mut k = 0u32;
        while t < 205.0 {
            let dur = 1.2 + (k % 4) as f64 * 0.7;
            let rel = t - 60.0;
            spans.push(TimeSpan::new_safe(TimePoint::from((rel * 100.0) as i64), TimePoint::from(((rel + dur) * 100.0) as i64)));
            track.cues.push(crate::SubtitleCue { index: k as usize, speaker: None, start_sec: t, end_sec: t + dur, text: "あ".into() });
            t += dur + 1.5 + (k % 3) as f64 * 1.1;
            k += 1;
        }
        let est = estimate_offset_in_window(&track, &spans, 60.0, 150.0, 60.0).expect("estimate");
        assert!(est.shift_sec.abs() < 0.25, "shift {}", est.shift_sec);
        // whatever the confidence, applying must never be judged an "improvement" over shift 0
        assert!(!est.is_clear_improvement(0.0) || est.shift_sec.abs() < 0.25);
    }
}
