//! Subtitle resynchronisation against the audio of a local video.
//!
//! The soundtrack is extracted by the user's `ffmpeg` (mono, 8 kHz, voice band), turned into a speech-activity signal by an energy
//! detector, and compared with the signal made of the subtitle cues (a cue = speech expected). The shift that makes the two
//! signals agree best is searched by normalised cross-correlation, coarse (100 ms) then fine (20 ms). On long videos the shift is also
//! measured on the first and last thirds so that a constant drift (frame-rate mismatch) is corrected too.
//!
//! This is deliberately **not** `alass`: alass-core is GPL-3.0 and this project is MIT. What this does is simpler: one offset, plus a
//! linear drift; it does not find cuts in the middle of the film (an advert break added or removed). When the match is not clear
//! the result says so and nothing is applied: the manual offset stays available.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use immersion_core::study::Cue;
use serde::Serialize;

/// Sample rate asked from ffmpeg.
pub const RATE: u32 = 8000;
/// Resolution of the fine signals (seconds).
const FINE: f64 = 0.02;
/// Coarse resolution = `COARSE_STEP` fine bins.
const COARSE_STEP: usize = 5;
/// Largest shift searched when nothing is known (seconds, both directions).
pub const MAX_SHIFT: f64 = 180.0;
/// Audio older than this is refused (a 6 h file is not an episode): bounds memory (8 kHz × 2 bytes × 3 h = 173 MB).
const MAX_SECONDS: f64 = 3.0 * 3600.0;
/// A match must reach this correlation to be applied.
const MIN_SCORE: f64 = 0.12;
/// ... and beat the best unrelated shift by this much.
const MIN_MARGIN: f64 = 0.04;

#[derive(Debug, Clone, PartialEq)]
pub enum ResyncError {
    NoFfmpeg,
    Ffmpeg(String),
    NoAudio,
    NoSpeech,
    NoCues,
    TooLong,
    /// No shift matches clearly (wrong subtitles for this video, or an audio track in another language).
    Unclear { score: f64 },
}

impl std::fmt::Display for ResyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoFfmpeg => write!(f, "ffmpeg est introuvable : installez-le (ou ajoutez-le au PATH) pour resynchroniser, ou réglez le décalage à la main."),
            Self::Ffmpeg(m) => write!(f, "ffmpeg n’a pas pu lire l’audio : {m}"),
            Self::NoAudio => write!(f, "Aucune piste audio exploitable dans ce fichier."),
            Self::NoSpeech => write!(f, "Aucune parole détectée dans l’audio (silence ou bruit uniquement)."),
            Self::NoCues => write!(f, "Ces sous-titres ne contiennent aucune réplique."),
            Self::TooLong => write!(f, "Fichier trop long pour la resynchronisation automatique."),
            Self::Unclear { score } => write!(f, "Aucun décalage ne correspond nettement (confiance {score:.2}) : ces sous-titres ne sont peut-être pas ceux de cette vidéo, ou la piste audio n’est pas la bonne. Réglez le décalage à la main."),
        }
    }
}

impl std::error::Error for ResyncError {}

/// What the page needs to move its cues: `offset` seconds at the first cue, `drift` more seconds by the last one (0 when constant).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Alignment {
    pub offset: f64,
    pub drift: f64,
    /// Time of the cue the offset is measured at, and of the one the drift ends at: the page interpolates between them.
    pub t0: f64,
    pub t1: f64,
    /// Correlation of the match (0–1; real recordings with music land around 0.15–0.5).
    pub score: f64,
}

// ---------------------------------------------------------------------------------------------------------------- audio

/// Mono 8 kHz voice-band PCM of audio track `audio_index` (0 = first), read from ffmpeg's standard output. Nothing is written to disk.
pub fn extract_pcm(video: &Path, audio_index: u32) -> Result<Vec<i16>, ResyncError> {
    if !video.is_file() {
        return Err(ResyncError::Ffmpeg("fichier introuvable".into()));
    }
    let map = format!("0:a:{audio_index}");
    let mut child = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(video)
        .args(["-map", &map, "-vn", "-sn", "-dn", "-ac", "1", "-ar", &RATE.to_string(), "-af", "highpass=f=200,lowpass=f=3400", "-t", &MAX_SECONDS.to_string(), "-f", "s16le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { ResyncError::NoFfmpeg } else { ResyncError::Ffmpeg(e.to_string()) })?;
    let mut raw = Vec::new();
    child.stdout.take().expect("piped").read_to_end(&mut raw).map_err(|e| ResyncError::Ffmpeg(e.to_string()))?;
    let mut err = String::new();
    if let Some(mut s) = child.stderr.take() {
        let _ = s.by_ref().take(4096).read_to_string(&mut err);
    }
    let status = child.wait().map_err(|e| ResyncError::Ffmpeg(e.to_string()))?;
    if raw.len() < (RATE as usize) * 2 {
        // nothing came out: the track does not exist, or ffmpeg failed
        return if err.contains("matches no streams") || err.contains("Stream map") { Err(ResyncError::NoAudio) } else if !status.success() { Err(ResyncError::Ffmpeg(err.lines().last().unwrap_or("échec").to_string())) } else { Err(ResyncError::NoAudio) };
    }
    Ok(raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())
}

/// Speech activity per `FINE` bin (0.0 or 1.0): frame energy in dB against the recording's own noise floor and speech level.
pub fn speech_activity(pcm: &[i16], rate: u32) -> Vec<f32> {
    let frame = ((rate as f64) * FINE).round() as usize;
    if frame == 0 || pcm.len() < frame * 10 {
        return Vec::new();
    }
    let db: Vec<f32> = pcm
        .chunks_exact(frame)
        .map(|c| {
            let e = c.iter().map(|&s| (s as f64 / 32768.0).powi(2)).sum::<f64>() / frame as f64;
            (10.0 * (e + 1e-10).log10()) as f32
        })
        .collect();
    let mut sorted = db.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q) as usize];
    let (floor, level) = (at(0.10), at(0.92));
    if level - floor < 8.0 {
        return Vec::new(); // no contrast between quiet and loud: there is no speech to follow
    }
    let threshold = floor + 0.4 * (level - floor);
    let mut act: Vec<bool> = db.iter().map(|&d| d > threshold).collect();
    // close short gaps (< 200 ms: breaths, consonants) then drop short bursts (< 100 ms: clicks)
    let (gap, burst) = ((0.2 / FINE) as usize, (0.1 / FINE) as usize);
    fill_runs(&mut act, false, gap, true);
    fill_runs(&mut act, true, burst, false);
    act.into_iter().map(|a| if a { 1.0 } else { 0.0 }).collect()
}

/// Sets runs of `value` shorter than `max` to `to`, except at the edges of the signal.
fn fill_runs(a: &mut [bool], value: bool, max: usize, to: bool) {
    let mut i = 0;
    while i < a.len() {
        if a[i] != value {
            i += 1;
            continue;
        }
        let start = i;
        while i < a.len() && a[i] == value {
            i += 1;
        }
        if i - start < max && start > 0 && i < a.len() {
            a[start..i].iter_mut().for_each(|x| *x = to);
        }
    }
}

/// Signal of the cues on the same grid: 1.0 while a cue is displayed.
pub fn cue_activity(cues: &[Cue], bins: usize) -> Vec<f32> {
    let mut s = vec![0.0f32; bins];
    for c in cues {
        if c.end <= c.start || c.start < 0.0 {
            continue;
        }
        let a = ((c.start / FINE) as usize).min(bins);
        let b = ((c.end / FINE).ceil() as usize).min(bins);
        s[a..b].iter_mut().for_each(|x| *x = 1.0);
    }
    s
}

// ------------------------------------------------------------------------------------------------------------ correlation

fn pool(x: &[f32], k: usize) -> Vec<f32> {
    x.chunks(k).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect()
}

struct Prefix {
    sum: Vec<f64>,
    sq: Vec<f64>,
}

impl Prefix {
    fn new(x: &[f32]) -> Self {
        let (mut sum, mut sq) = (vec![0.0; x.len() + 1], vec![0.0; x.len() + 1]);
        for (i, &v) in x.iter().enumerate() {
            sum[i + 1] = sum[i] + v as f64;
            sq[i + 1] = sq[i] + (v as f64) * (v as f64);
        }
        Self { sum, sq }
    }
    fn sum(&self, a: usize, b: usize) -> f64 {
        self.sum[b] - self.sum[a]
    }
    fn sq(&self, a: usize, b: usize) -> f64 {
        self.sq[b] - self.sq[a]
    }
}

/// Pearson correlation of `subs[t]` with `audio[t + d]` over the part where both exist, for each `d` in `range`
/// (inclusive, in bins), weighted by the fraction of the subtitle signal that overlaps the audio.
fn correlate(audio: &[f32], subs: &[f32], range: std::ops::RangeInclusive<i64>) -> Vec<(i64, f64)> {
    let (pa, ps) = (Prefix::new(audio), Prefix::new(subs));
    let total_subs = ps.sum(0, subs.len()).max(1e-9);
    let mut out = Vec::new();
    for d in range {
        // subs index t valid when 0 <= t < subs.len() and 0 <= t + d < audio.len()
        let lo = (-d).max(0) as usize;
        let hi = ((audio.len() as i64 - d).min(subs.len() as i64)).max(0) as usize;
        if hi <= lo + 10 {
            continue;
        }
        let n = (hi - lo) as f64;
        let a0 = (lo as i64 + d) as usize;
        let a1 = a0 + (hi - lo);
        let dot: f64 = subs[lo..hi].iter().zip(&audio[a0..a1]).map(|(&s, &a)| s as f64 * a as f64).sum();
        let (sa, sb) = (pa.sum(a0, a1), ps.sum(lo, hi));
        let (qa, qb) = (pa.sq(a0, a1), ps.sq(lo, hi));
        let cov = dot - sa * sb / n;
        let va = qa - sa * sa / n;
        let vb = qb - sb * sb / n;
        if va <= 1e-9 || vb <= 1e-9 {
            continue;
        }
        let kept = sb / total_subs; // share of the dialogue that lies inside the audio
        out.push((d, cov / (va * vb).sqrt() * kept));
    }
    out
}

fn best(scores: &[(i64, f64)]) -> Option<(i64, f64)> {
    scores.iter().copied().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
}

/// (shift in fine bins, score, best score further than `exclude` coarse bins from the peak) for `subs` against `audio`.
fn search(audio: &[f32], subs: &[f32], centre: i64, radius: f64) -> Option<(i64, f64, f64)> {
    let step = COARSE_STEP as i64;
    let (ca, cs) = (pool(audio, COARSE_STEP), pool(subs, COARSE_STEP));
    let r = (radius / (FINE * COARSE_STEP as f64)).ceil() as i64;
    let c0 = centre.div_euclid(step);
    let coarse = correlate(&ca, &cs, (c0 - r)..=(c0 + r));
    let (peak, score) = best(&coarse)?;
    // the strongest score that is not a neighbour of the peak: unrelated alignments of the same speech rhythm
    let exclude = (3.0 / (FINE * COARSE_STEP as f64)) as i64;
    let second = coarse.iter().filter(|(d, _)| (d - peak).abs() > exclude).map(|x| x.1).fold(f64::MIN, f64::max).max(0.0);
    let fine = correlate(audio, subs, (peak * step - 2 * step)..=(peak * step + 2 * step));
    let (shift, fine_score) = best(&fine)?;
    Some((shift, fine_score.max(score), second))
}

/// Offset (seconds) of the cues against the audio, with its score; `None` when nothing matches clearly.
fn measure(audio: &[f32], cues: &[Cue], centre: f64, radius: f64) -> Option<(f64, f64)> {
    let subs = cue_activity(cues, audio.len());
    let (shift, score, second) = search(audio, &subs, (centre / FINE).round() as i64, radius)?;
    (score >= MIN_SCORE && score - second >= MIN_MARGIN).then_some((shift as f64 * FINE, score))
}

/// Aligns `cues` with the speech found in `pcm`.
pub fn align(pcm: &[i16], rate: u32, cues: &[Cue]) -> Result<Alignment, ResyncError> {
    let cues: Vec<Cue> = cues.iter().filter(|c| c.end > c.start).cloned().collect();
    if cues.len() < 5 {
        return Err(ResyncError::NoCues);
    }
    if pcm.len() as f64 / rate as f64 > MAX_SECONDS {
        return Err(ResyncError::TooLong);
    }
    let audio = speech_activity(pcm, rate);
    if audio.is_empty() {
        return Err(ResyncError::NoSpeech);
    }
    let subs = cue_activity(&cues, audio.len() + (MAX_SHIFT / FINE) as usize);
    let Some((shift, score, second)) = search(&audio, &subs, 0, MAX_SHIFT) else { return Err(ResyncError::Unclear { score: 0.0 }) };
    if score < MIN_SCORE || score - second < MIN_MARGIN {
        return Err(ResyncError::Unclear { score });
    }
    let offset = shift as f64 * FINE;
    let first = cues.iter().map(|c| c.start).fold(f64::MAX, f64::min);
    let last = cues.iter().map(|c| c.end).fold(0.0, f64::max);
    let mut result = Alignment { offset, drift: 0.0, t0: first, t1: last, score };

    // drift: the same measurement on the first and the last third of the dialogue, close to the global offset
    if last - first > 600.0 {
        let third = (last - first) / 3.0;
        let head: Vec<Cue> = cues.iter().filter(|c| c.start < first + third).cloned().collect();
        let tail: Vec<Cue> = cues.iter().filter(|c| c.start > last - third).cloned().collect();
        if let (Some((d0, s0)), Some((d1, s1))) = (measure(&audio, &head, offset, 8.0), measure(&audio, &tail, offset, 8.0)) {
            let mid = |v: &[Cue]| v.iter().map(|c| (c.start + c.end) / 2.0).sum::<f64>() / v.len() as f64;
            let (m0, m1) = (mid(&head), mid(&tail));
            if (d1 - d0).abs() >= 0.25 && m1 > m0 {
                // line through (m0, d0) and (m1, d1), expressed at the first and last cue
                let slope = (d1 - d0) / (m1 - m0);
                result = Alignment { offset: d0 + slope * (first - m0), drift: slope * (last - first), t0: first, t1: last, score: s0.min(s1) };
            }
        }
    }
    Ok(result)
}

/// Extracts the audio of `video` and aligns `cues` with it (blocking: run it on a worker thread).
pub fn resync_file(video: &Path, audio_index: u32, cues: &[Cue]) -> Result<Alignment, ResyncError> {
    align(&extract_pcm(video, audio_index)?, RATE, cues)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic "dialogue": lines of varied lengths and gaps (seconds).
    fn dialogue(total: f64) -> Vec<(f64, f64)> {
        dialogue_seeded(total, 12345)
    }

    fn dialogue_seeded(total: f64, seed: u64) -> Vec<(f64, f64)> {
        let (mut t, mut out, mut x) = (12.0, Vec::new(), seed);
        let mut rnd = move || {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((x >> 33) as f64) / (1u64 << 31) as f64
        };
        while t < total - 10.0 {
            let len = 1.2 + rnd() * 3.5;
            out.push((t, t + len));
            t += len + 1.0 + rnd() * 9.0;
        }
        out
    }

    /// PCM where the given spans carry a noisy voiced signal over a quiet background.
    fn pcm_of(spans: &[(f64, f64)], total: f64) -> Vec<i16> {
        let n = (total * RATE as f64) as usize;
        let mut x = 99u64;
        let mut noise = move || {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (((x >> 33) as f64) / (1u64 << 31) as f64) - 0.5
        };
        (0..n)
            .map(|i| {
                let t = i as f64 / RATE as f64;
                let speaking = spans.iter().any(|&(a, b)| t >= a && t < b);
                let tone = (t * 2.0 * std::f64::consts::PI * 180.0).sin() + 0.5 * (t * 2.0 * std::f64::consts::PI * 540.0).sin();
                let v = if speaking { 0.25 * tone + 0.1 * noise() } else { 0.004 * noise() };
                (v * 32767.0) as i16
            })
            .collect()
    }

    fn cues_of(spans: &[(f64, f64)], shift: f64, scale: f64) -> Vec<Cue> {
        spans.iter().map(|&(a, b)| Cue { start: a * scale + shift, end: b * scale + shift, text: "あ".into() }).collect()
    }

    #[test]
    fn a_constant_offset_is_recovered_within_a_fraction_of_a_second() {
        let spans = dialogue(600.0);
        let pcm = pcm_of(&spans, 600.0);
        for wrong_by in [-23.4, -2.0, 0.0, 3.7, 41.2] {
            // the file's cues are `wrong_by` early: the cure is +… the other way
            let cues = cues_of(&spans, wrong_by, 1.0);
            let a = align(&pcm, RATE, &cues).unwrap_or_else(|e| panic!("{wrong_by}: {e}"));
            assert!((a.offset + wrong_by).abs() < 0.15, "wrong by {wrong_by}, found {:.3}", a.offset);
            assert!(a.drift.abs() < 0.3);
        }
    }

    #[test]
    fn a_drift_is_recovered_on_a_long_video() {
        let spans = dialogue(1500.0);
        let pcm = pcm_of(&spans, 1500.0);
        // subtitles written for a video that runs 0.1 % slower: 1.5 s apart after 25 minutes
        let cues = cues_of(&spans, 2.0, 1.001);
        let a = align(&pcm, RATE, &cues).unwrap();
        assert!(a.drift.abs() > 0.8, "drift {:.2}", a.drift);
        // applying it makes every cue land on its speech
        let fix = |t: f64| t + a.offset + a.drift * (t - a.t0) / (a.t1 - a.t0);
        let worst = spans.iter().zip(&cues).map(|(s, c)| (fix(c.start) - s.0).abs()).fold(0.0, f64::max);
        assert!(worst < 0.4, "worst residual {worst:.2}s");
    }

    #[test]
    fn unrelated_subtitles_are_not_applied() {
        let spans = dialogue(600.0);
        let pcm = pcm_of(&spans, 600.0);
        // dialogue of another episode: other lengths, other gaps
        let other = dialogue_seeded(600.0, 987_654_321);
        match align(&pcm, RATE, &cues_of(&other, 0.0, 1.0)) {
            Err(ResyncError::Unclear { .. }) => {}
            Ok(a) => panic!("must not claim a match for unrelated subtitles, got offset {:.2} score {:.2}", a.offset, a.score),
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn silence_and_too_few_cues_are_reported() {
        let quiet = vec![0i16; (RATE * 60) as usize];
        assert_eq!(align(&quiet, RATE, &cues_of(&dialogue(60.0), 0.0, 1.0)), Err(ResyncError::NoSpeech));
        let spans = dialogue(300.0);
        assert_eq!(align(&pcm_of(&spans, 300.0), RATE, &cues_of(&spans[..2], 0.0, 1.0)), Err(ResyncError::NoCues));
    }

    #[test]
    fn a_missing_video_or_ffmpeg_is_an_explained_error() {
        let e = extract_pcm(Path::new("/definitely/not/here.mkv"), 0).unwrap_err();
        assert!(matches!(e, ResyncError::Ffmpeg(_)));
        assert!(!e.to_string().is_empty());
    }

    /// Real ffmpeg, real container: a synthetic soundtrack is encoded, read back and the offset is found. Skipped when ffmpeg is absent.
    #[test]
    fn ffmpeg_extracts_a_real_file_and_the_offset_is_found() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            eprintln!("ffmpeg not installed: skipped");
            return;
        }
        let spans = dialogue(240.0);
        let pcm = pcm_of(&spans, 240.0);
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("in.raw");
        std::fs::write(&wav, pcm.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        let video = dir.path().join("episode.mkv");
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "s16le", "-ar", "8000", "-ac", "1", "-i"])
            .arg(&wav)
            .args(["-f", "lavfi", "-i", "color=c=black:s=64x64:r=5:d=240", "-c:a", "libopus", "-c:v", "libx264", "-shortest", "-y"])
            .arg(&video)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("ffmpeg cannot encode the test file here: skipped");
            return;
        }
        let a = resync_file(&video, 0, &cues_of(&spans, -4.5, 1.0)).unwrap();
        assert!((a.offset - 4.5).abs() < 0.2, "found {:.3}", a.offset);
        assert!(matches!(resync_file(&video, 3, &cues_of(&spans, 0.0, 1.0)), Err(ResyncError::NoAudio)));
    }
}
