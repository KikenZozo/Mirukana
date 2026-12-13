//! Where does libass draw a subtitle line?
//!
//! The application lets **mpv draw the official subtitles** (styles, fonts, positions, signs of the ASS file) and puts invisible,
//! clickable boxes on the words. mpv does not say where it drew the text, so it is measured: a second, hidden libmpv instance plays a
//! black clip with the same subtitle file at the same picture size, renders the frame in memory at the time of each line, and the ink
//! (everything that is not black) is the text. Nothing is drawn twice on screen and the real player is never touched (no flicker).
//!
//! * [`SubProbe`] owns the hidden instance; [`SubProbe::measure`] returns the ink of one line as [`LineInk`], in fractions of the
//!   picture (0..1), so it stays valid when the window is resized.
//! * [`char_boxes`] spreads the characters of the line over the measured text rows (CJK glyphs are full width, so a character's
//!   position is its share of the row's width).
//!
//! Limits: embedded fonts of a container are not available to the hidden instance (external `.ass`/`.srt` files only); a line that
//! libass draws outside the picture or not at all has no ink and gets no boxes.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use immersion_mpv::{Mpv, Options};

mod worker;
pub use worker::{Measured, ProbeCue, ProbeJob, ProbeWorker};

/// A rectangle in fractions of the picture: `x0 <= x1`, `y0 <= y1`, all in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl NRect {
    pub fn width(&self) -> f32 {
        self.x1 - self.x0
    }
    pub fn height(&self) -> f32 {
        self.y1 - self.y0
    }
}

/// The ink of one subtitle line: its text rows, top to bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct LineInk {
    pub rows: Vec<NRect>,
}

impl LineInk {
    pub fn bounds(&self) -> NRect {
        let first = self.rows[0];
        self.rows.iter().fold(first, |a, r| NRect { x0: a.x0.min(r.x0), y0: a.y0.min(r.y0), x1: a.x1.max(r.x1), y1: a.y1.max(r.y1) })
    }
}

#[derive(Debug)]
pub enum ProbeError {
    /// libmpv is not installed, or has no software renderer.
    Unavailable(String),
    Failed(String),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProbeError::Unavailable(s) => write!(f, "subtitle probe unavailable: {s}"),
            ProbeError::Failed(s) => write!(f, "subtitle probe failed: {s}"),
        }
    }
}
impl std::error::Error for ProbeError {}

struct Shot {
    count: AtomicUsize,
    last: Mutex<Vec<u8>>,
}

/// The hidden libmpv instance.
/// Where the probe's black picture comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlackSource {
    /// mpv's `lavfi` input (needs `libavdevice` in libmpv).
    Lavfi,
    /// A two-frame black Y4M video written to the temp folder.
    Y4m,
}

pub struct SubProbe {
    mpv: Mpv,
    shot: Arc<Shot>,
    width: u32,
    height: u32,
    image: Option<std::path::PathBuf>,
}

/// mpv options that decide how the text looks. The player and the probe MUST use the same ones, or the boxes would not sit on the
/// text. Everything left out stays at mpv's defaults (the file's own ASS styles are used as written).
pub const SHARED_SUB_OPTIONS: &[(&str, &str)] = &[("sub-visibility", "yes"), ("sub-auto", "no")];

/// How the text is drawn: the file's own styles as authored, or one plain, regular-weight look for every file ("natural").
/// Both the player and the probe apply [`SubLook::options`], so the measured boxes sit on the text in either case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SubLook {
    /// `true`: every style of the file is replaced by one moderate, regular-weight, thinly outlined style.
    pub natural: bool,
    /// Size in percent (100 = normal).
    pub size_pct: u32,
}

impl SubLook {
    /// The file's own styles, untouched.
    pub fn original() -> SubLook {
        SubLook { natural: false, size_pct: 100 }
    }

    pub fn natural(size_pct: u32) -> SubLook {
        SubLook { natural: true, size_pct: size_pct.clamp(50, 200) }
    }

    /// The mpv options that produce this look. Every key is always given, so switching from one look to the other leaves nothing behind.
    pub fn options(&self) -> Vec<(String, String)> {
        let kv = |k: &str, v: String| (k.to_string(), v);
        if self.natural {
            let size = (40.0 * self.size_pct as f32 / 100.0).round().max(12.0);
            vec![
                kv("sub-ass-override", "force".into()),
                kv("sub-scale", "1.0".into()),
                kv("sub-bold", "no".into()),
                kv("sub-font-size", format!("{size}")),
                kv("sub-border-size", "2.2".into()),
                kv("sub-shadow-offset", "0.8".into()),
                kv("sub-use-margins", "no".into()),
                kv("sub-ass-force-margins", "no".into()),
                kv("sub-pos", "100".into()),
            ]
        } else {
            vec![
                kv("sub-ass-override", "no".into()),
                kv("sub-scale", "1.0".into()),
                kv("sub-bold", "no".into()),
                kv("sub-font-size", "55".into()),
                kv("sub-border-size", "3".into()),
                kv("sub-shadow-offset", "0".into()),
                kv("sub-use-margins", "no".into()),
                kv("sub-ass-force-margins", "no".into()),
                kv("sub-pos", "100".into()),
            ]
        }
    }
}

impl SubProbe {
    /// `aspect` is the picture's width / height (the video's display aspect) and `video_size` its size in pixels: libass scales
    /// outlines and shadows by the video's pixel size, so the hidden clip is scaled to the real video's size (a tiny clip would give
    /// huge outlines). `width` is the width of the measuring frame in pixels
    /// (the result is in fractions, so any value from 640 up works; larger is more precise and slower).
    /// Starts the probe. A black video of the real size comes from mpv's `lavfi`; a libmpv built without it gets a
    /// small black video file written to the temp folder instead.
    pub fn start(aspect: f32, video_size: (u32, u32), width: u32) -> Result<SubProbe, ProbeError> {
        // the macOS libmpv has no lavfi source (no libavdevice): go straight to the Y4M file there instead of waiting for a timeout
        let (first, second) = if cfg!(target_os = "macos") { (BlackSource::Y4m, BlackSource::Lavfi) } else { (BlackSource::Lavfi, BlackSource::Y4m) };
        match Self::start_with(aspect, video_size, width, first) {
            Ok(p) => Ok(p),
            Err(ProbeError::Unavailable(_)) | Err(ProbeError::Failed(_)) => Self::start_with(aspect, video_size, width, second),
        }
    }

    /// [`SubProbe::start`] with the black picture's source chosen (tests exercise both).
    pub fn start_with(aspect: f32, video_size: (u32, u32), width: u32, black: BlackSource) -> Result<SubProbe, ProbeError> {
        Mpv::available().map_err(|e| ProbeError::Unavailable(e.to_string()))?;
        let width = width.clamp(320, 3840);
        let height = ((width as f32 / aspect.clamp(0.5, 4.0)).round() as u32).max(64);
        let extra = vec![
            ("ao".to_string(), "null".to_string()),
            ("pause".to_string(), "yes".to_string()),
            ("hwdec".to_string(), "no".to_string()),
            ("keep-open".to_string(), "yes".to_string()),
            ("osd-level".to_string(), "0".to_string()),
            ("video-aspect-override".to_string(), format!("{aspect}")),
        ];
        let mpv = Mpv::start(&Options { embedded: true, extra, ..Default::default() }, |_| {}).map_err(|e| ProbeError::Unavailable(e.to_string()))?;
        let shot = Arc::new(Shot { count: AtomicUsize::new(0), last: Mutex::new(Vec::new()) });
        let s = shot.clone();
        mpv.start_frames(width, height, move |f| {
            *s.last.lock().unwrap_or_else(|e| e.into_inner()) = f.rgb0.to_vec();
            s.count.fetch_add(1, Ordering::SeqCst);
        })
        .map_err(|e| ProbeError::Unavailable(format!("no software renderer in this libmpv: {e}")))?;
        for (k, v) in SHARED_SUB_OPTIONS {
            let _ = mpv.set(k, v);
        }
        for (k, v) in SubLook::original().options() {
            let _ = mpv.set(&k, &v);
        }
        // a black video of the real video's size (libass scales outlines by the video's pixel size), paused on its first frame;
        // a line is brought on screen by shifting the subtitles (`sub-delay`), not by seeking
        let (vw, vh) = (video_size.0.clamp(64, 8192), video_size.1.clamp(36, 4320));
        let (source, image) = match black {
            BlackSource::Lavfi => (format!("av://lavfi:color=c=black:s={vw}x{vh}:r=1:d=100000"), None),
            BlackSource::Y4m => {
                static SEQ: AtomicUsize = AtomicUsize::new(0);
                let path = std::env::temp_dir().join(format!("mirukana-probe-{}-{}.y4m", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
                // two black grey-scale frames (Y = 0 is black in grey-scale and clips to black in limited range): a tiny uncompressed video every libmpv can read
                let mut data = format!("YUV4MPEG2 W{vw} H{vh} F1:1 Ip A1:1 Cmono\n").into_bytes();
                for _ in 0..2 {
                    data.extend_from_slice(b"FRAME\n");
                    data.resize(data.len() + (vw * vh) as usize, 0);
                }
                std::fs::write(&path, data).map_err(|e| ProbeError::Unavailable(format!("cannot write the black video: {e}")))?;
                (path.to_string_lossy().into_owned(), Some(path))
            }
        };
        mpv.command(&["loadfile", &source]).map_err(|e| ProbeError::Failed(e.to_string()))?;
        let me = SubProbe { mpv, shot, width, height, image };
        me.wait("the black picture", Duration::from_secs(10), |p| p.shot.count.load(Ordering::SeqCst) >= 1 && p.mpv.get("video-params/w").is_some())
            .map_err(|e| ProbeError::Unavailable(e.to_string()))?;
        Ok(me)
    }

    pub fn frame_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn wait(&self, what: &str, within: Duration, mut done: impl FnMut(&SubProbe) -> bool) -> Result<(), ProbeError> {
        let end = Instant::now() + within;
        while Instant::now() < end {
            if done(self) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        Err(ProbeError::Failed(format!("timed out waiting for {what}")))
    }

    /// Applies a look (see [`SubLook`]).
    pub fn set_look(&self, look: &SubLook) {
        for (k, v) in look.options() {
            let _ = self.mpv.set(&k, &v);
        }
    }

    /// Loads the subtitle file (replacing the previous one).
    pub fn load(&self, sub_file: &Path) -> Result<(), ProbeError> {
        let _ = self.mpv.command(&["sub-remove"]);
        self.mpv.command(&["sub-add", &sub_file.to_string_lossy(), "select"]).map_err(|e| ProbeError::Failed(e.to_string()))
    }

    /// The current picture as `rgb0` (for diagnostics and tests).
    pub fn grab(&self) -> Result<Vec<u8>, ProbeError> {
        self.render()
    }

    fn render(&self) -> Result<Vec<u8>, ProbeError> {
        let before = self.shot.count.load(Ordering::SeqCst);
        self.mpv.resend();
        self.wait("a frame", Duration::from_secs(3), |p| p.shot.count.load(Ordering::SeqCst) > before)?;
        Ok(self.shot.last.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    /// The ink of the line shown at `time` (seconds). `text` is what mpv must report as the current line (`sub-text`) before the
    /// frame is taken, so the picture is the right one. `None`: nothing was drawn (the line is outside the picture or empty).
    pub fn measure(&self, time: f64, text: &str) -> Result<Option<LineInk>, ProbeError> {
        self.mpv.set("sub-delay", &format!("{:.3}", -time)).map_err(|e| ProbeError::Failed(e.to_string()))?;
        let want = normalise(text);
        let want_rows = text.split('\n').filter(|l| !l.trim().is_empty()).count().max(1);
        let ready = self.wait("the line", Duration::from_secs(3), |p| p.mpv.get("sub-text").map(|t| normalise(&t) == want).unwrap_or(false));
        if ready.is_err() {
            return Ok(None); // the file has no such line at that time (shifted, removed): nothing to measure
        }
        // the first picture after the seek can still be the previous one: take two and keep the second once they agree
        let mut prev = self.render()?;
        for _ in 0..6 {
            let next = self.render()?;
            if next == prev {
                return Ok(ink_rows(&next, self.width, self.height, want_rows));
            }
            prev = next;
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(ink_rows(&prev, self.width, self.height, want_rows))
    }

    pub fn close(&self) {
        self.mpv.close();
        if let Some(p) = &self.image {
            let _ = std::fs::remove_file(p);
        }
    }
}

impl Drop for SubProbe {
    fn drop(&mut self) {
        self.mpv.close();
        if let Some(p) = &self.image {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn normalise(s: &str) -> String {
    s.replace("\\N", "\n").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Rows of ink of an `rgb0` picture (black background). A pixel is ink when one of its colour channels is above a small threshold
/// (anti-aliased edges and the outline included).
pub fn ink_rows(rgb0: &[u8], w: u32, h: u32, expected_rows: usize) -> Option<LineInk> {
    let (w, h) = (w as usize, h as usize);
    if rgb0.len() < w * h * 4 {
        return None;
    }
    let mut row_min = vec![usize::MAX; h];
    let mut row_max = vec![0usize; h];
    let mut row_count = vec![0usize; h];
    for y in 0..h {
        let row = &rgb0[y * w * 4..(y + 1) * w * 4];
        for (x, p) in row.chunks_exact(4).enumerate() {
            if p[0] > 12 || p[1] > 12 || p[2] > 12 {
                row_min[y] = row_min[y].min(x);
                row_max[y] = row_max[y].max(x);
                row_count[y] += 1;
            }
        }
    }
    let ink_rows: Vec<usize> = (0..h).filter(|&y| row_count[y] > 0).collect();
    if ink_rows.is_empty() {
        return None;
    }
    // bands of consecutive rows; a band is split again at a clear valley of the ink (two text lines whose outlines touch)
    let mut bands: Vec<(usize, usize)> = Vec::new();
    let mut start = ink_rows[0];
    let mut prev = start;
    for &y in &ink_rows[1..] {
        if y > prev + 1 {
            bands.push((start, prev));
            start = y;
        }
        prev = y;
    }
    bands.push((start, prev));
    // two text lines whose outlines touch form one band: cut the tallest band in equal parts until the expected number of rows
    let mut split = bands;
    while split.len() < expected_rows.min(8) {
        let (i, &(a, b)) = split.iter().enumerate().max_by_key(|(_, (a, b))| b - a).unwrap();
        if b - a < 8 {
            break;
        }
        let mid = a + (b - a) / 2;
        split[i] = (a, mid);
        split.insert(i + 1, (mid + 1, b));
    }
    let rows = split
        .into_iter()
        .filter(|&(a, b)| b + 1 - a >= 3)
        .map(|(a, b)| {
            let x0 = (a..=b).map(|y| row_min[y]).min().unwrap_or(0);
            let x1 = (a..=b).map(|y| row_max[y]).max().unwrap_or(0);
            NRect { x0: x0 as f32 / w as f32, y0: a as f32 / h as f32, x1: (x1 + 1) as f32 / w as f32, y1: (b + 1) as f32 / h as f32 }
        })
        .collect::<Vec<_>>();
    if rows.is_empty() { None } else { Some(LineInk { rows }) }
}

/// Advance width of a character relative to a full-width CJK glyph.
pub fn char_weight(c: char) -> f32 {
    match c {
        ' ' | '\u{3000}' => 0.3,
        c if c.is_ascii_digit() => 0.55,
        c if c.is_ascii_alphabetic() => 0.55,
        c if c.is_ascii_punctuation() => 0.35,
        '\u{FF61}'..='\u{FF9F}' => 0.5, // half-width katakana
        _ => 1.0,
    }
}

/// One box per character of `text` (newlines ignored: they only separate rows), as `(char index, rect)`. The characters fill the
/// measured rows in reading order, each row taking a share of the text in proportion to its ink width.
pub fn char_boxes(text: &str, ink: &LineInk) -> Vec<(usize, NRect)> {
    let chars: Vec<(usize, char)> = text.chars().enumerate().filter(|(_, c)| *c != '\n' && *c != '\r').collect();
    if chars.is_empty() || ink.rows.is_empty() {
        return Vec::new();
    }
    let weights: Vec<f32> = chars.iter().map(|(_, c)| char_weight(*c)).collect();
    let total_w: f32 = weights.iter().sum();
    let total_ink: f32 = ink.rows.iter().map(|r| r.width()).sum();
    let explicit_rows = text.split('\n').filter(|l| !l.trim().is_empty()).count();
    // one explicit text line per ink row: use the text's own line breaks; otherwise share by ink width
    let mut out = Vec::with_capacity(chars.len());
    if explicit_rows == ink.rows.len() && explicit_rows > 1 {
        let mut i = 0;
        for (line, rect) in text.split('\n').filter(|l| !l.trim().is_empty()).zip(&ink.rows) {
            let ws: Vec<f32> = line.chars().filter(|c| *c != '\r').map(char_weight).collect();
            let sum: f32 = ws.iter().sum::<f32>().max(0.001);
            let mut x = rect.x0;
            for w in ws {
                let dx = rect.width() * w / sum;
                if let Some((idx, _)) = chars.get(i) {
                    out.push((*idx, NRect { x0: x, y0: rect.y0, x1: x + dx, y1: rect.y1 }));
                }
                x += dx;
                i += 1;
            }
        }
        return out;
    }
    let mut it = chars.iter().zip(weights.iter());
    let mut taken = 0.0f32;
    for (ri, rect) in ink.rows.iter().enumerate() {
        let share = if ri + 1 == ink.rows.len() { total_w - taken } else { total_w * rect.width() / total_ink.max(0.0001) };
        let mut used = 0.0f32;
        let mut x = rect.x0;
        for (&(idx, _), &w) in it.by_ref() {
            let dx = rect.width() * w / share.max(0.001);
            out.push((idx, NRect { x0: x, y0: rect.y0, x1: (x + dx).min(rect.x1.max(x + dx)), y1: rect.y1 }));
            x += dx;
            used += w;
            if used >= share - 0.25 * w.max(0.3) {
                break;
            }
        }
        taken += used;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize, rects: &[(usize, usize, usize, usize)]) -> Vec<u8> {
        let mut px = vec![0u8; w * h * 4];
        for &(x0, y0, x1, y1) in rects {
            for y in y0..y1 {
                for x in x0..x1 {
                    px[(y * w + x) * 4] = 255;
                }
            }
        }
        px
    }

    #[test]
    fn black_picture_has_no_ink() {
        assert!(ink_rows(&picture(100, 50, &[]), 100, 50, 1).is_none());
    }

    #[test]
    fn one_block_is_one_row_in_fractions() {
        let ink = ink_rows(&picture(200, 100, &[(20, 80, 180, 95)]), 200, 100, 1).unwrap();
        assert_eq!(ink.rows.len(), 1);
        let r = ink.rows[0];
        assert!((r.x0 - 0.1).abs() < 1e-3 && (r.x1 - 0.9).abs() < 1e-3 && (r.y0 - 0.8).abs() < 1e-3 && (r.y1 - 0.95).abs() < 1e-3);
    }

    #[test]
    fn two_separate_blocks_are_two_rows() {
        let ink = ink_rows(&picture(200, 100, &[(20, 60, 180, 70), (40, 75, 160, 85)]), 200, 100, 2).unwrap();
        assert_eq!(ink.rows.len(), 2);
        assert!(ink.rows[0].y1 < ink.rows[1].y0);
    }

    #[test]
    fn one_tall_band_is_cut_into_the_expected_rows() {
        let ink = ink_rows(&picture(200, 100, &[(20, 50, 180, 90)]), 200, 100, 2).unwrap();
        assert_eq!(ink.rows.len(), 2);
        assert!(ink.rows[0].y1 <= ink.rows[1].y0 + 0.011);
    }

    #[test]
    fn specks_of_one_row_are_not_text() {
        assert!(ink_rows(&picture(100, 50, &[(10, 10, 20, 11)]), 100, 50, 1).is_none());
    }

    #[test]
    fn characters_share_the_row_by_width() {
        let ink = LineInk { rows: vec![NRect { x0: 0.2, y0: 0.8, x1: 0.8, y1: 0.9 }] };
        let b = char_boxes("今日はいい", &ink);
        assert_eq!(b.len(), 5);
        assert!((b[0].1.x0 - 0.2).abs() < 1e-5 && (b[4].1.x1 - 0.8).abs() < 1e-5);
        assert!((b[1].1.width() - 0.12).abs() < 1e-4, "{:?}", b[1]);
        assert!(b.windows(2).all(|w| (w[0].1.x1 - w[1].1.x0).abs() < 1e-5), "no gap, no overlap");
    }

    #[test]
    fn latin_letters_are_narrower_than_japanese() {
        let ink = LineInk { rows: vec![NRect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 0.1 }] };
        let b = char_boxes("aあ", &ink);
        assert!(b[0].1.width() < b[1].1.width());
    }

    #[test]
    fn explicit_line_breaks_follow_the_rows() {
        let ink = LineInk { rows: vec![NRect { x0: 0.3, y0: 0.7, x1: 0.7, y1: 0.8 }, NRect { x0: 0.4, y0: 0.82, x1: 0.6, y1: 0.92 }] };
        let b = char_boxes("四文字です\n二行", &ink);
        assert_eq!(b.len(), 7);
        assert!(b[..5].iter().all(|(_, r)| r.y0 == 0.7) && b[5..].iter().all(|(_, r)| r.y0 == 0.82));
        assert!((b[5].1.x0 - 0.4).abs() < 1e-5);
    }

    #[test]
    fn a_wrapped_line_is_spread_over_two_rows() {
        let ink = LineInk { rows: vec![NRect { x0: 0.1, y0: 0.7, x1: 0.9, y1: 0.8 }, NRect { x0: 0.1, y0: 0.82, x1: 0.5, y1: 0.92 }] };
        let b = char_boxes(&"あ".repeat(30), &ink);
        assert_eq!(b.len(), 30);
        let first_row = b.iter().filter(|(_, r)| r.y0 == 0.7).count();
        assert!((18..=22).contains(&first_row), "two thirds on the first row: {first_row}");
    }
}
