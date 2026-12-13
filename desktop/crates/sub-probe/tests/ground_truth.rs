//! The probe must agree with what mpv really draws over a real video: the same line is rendered over the HEVC clip with the
//! subtitle shown and hidden, and the area that changed is compared with the probe's measurement.
//! (Regression: a hidden clip of a different pixel size made libass scale the outlines ×30.)

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use immersion_mpv::{Mpv, Options};
use mirukana_sub_probe::{BlackSource, SubProbe};

fn here(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join(name)
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timeout: {what}");
}

/// (x0, y0, x1, y1) in fractions of the picture, of what differs between two `rgb0` pictures.
fn diff_bbox(a: &[u8], b: &[u8], w: usize, h: usize) -> Option<(f32, f32, f32, f32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    let mut any = false;
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let d = (0..3).map(|k| (a[i + k] as i32 - b[i + k] as i32).abs()).max().unwrap();
            if d > 20 {
                any = true;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    any.then(|| (x0 as f32 / w as f32, y0 as f32 / h as f32, (x1 + 1) as f32 / w as f32, (y1 + 1) as f32 / h as f32))
}

// the macOS libmpv has no lavfi generator (no libavdevice): there the probe uses the Y4M file, tested below
#[test]
#[cfg_attr(target_os = "macos", ignore = "this libmpv has no lavfi source")]
fn the_probe_finds_the_same_text_area_as_a_real_render_over_the_video() {
    ground_truth(BlackSource::Lavfi);
}

#[test]
fn the_y4m_fallback_gives_the_same_area() {
    ground_truth(BlackSource::Y4m);
}

fn ground_truth(black: BlackSource) {
    if Mpv::available().is_err() {
        eprintln!("SKIPPED: no libmpv");
        return;
    }
    let extra = vec![("ao".to_string(), "null".to_string()), ("pause".to_string(), "yes".to_string())];
    let mpv = Mpv::start(&Options { embedded: true, extra, ..Default::default() }, |_| {}).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let last: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let (c, l) = (count.clone(), last.clone());
    mpv.start_frames(640, 360, move |f| {
        *l.lock().unwrap() = f.rgb0.to_vec();
        c.fetch_add(1, Ordering::SeqCst);
    })
    .unwrap();
    for (k, v) in [("sub-auto", "no"), ("sub-ass-override", "no"), ("sub-visibility", "yes")] {
        let _ = mpv.set(k, v);
    }
    mpv.command(&["loadfile", &here("hevc10.mkv").to_string_lossy()]).unwrap();
    wait_for("the picture", || count.load(Ordering::SeqCst) >= 2);
    mpv.command(&["sub-add", &here("ep01.ja.ass").to_string_lossy(), "select"]).unwrap();
    mpv.command(&["seek", "3.0", "absolute+exact"]).ok(); // the clip is 3 s long: the line is on screen from 1 s to 6 s
    mpv.command(&["seek", "1.5", "absolute+exact"]).unwrap();
    wait_for("the line", || mpv.get("sub-text").map(|t| t.contains("今日")).unwrap_or(false));
    let grab = |mpv: &Mpv| {
        let mut prev = Vec::new();
        for _ in 0..8 {
            let before = count.load(Ordering::SeqCst);
            mpv.resend();
            wait_for("a frame", || count.load(Ordering::SeqCst) > before);
            std::thread::sleep(Duration::from_millis(40));
            let now = last.lock().unwrap().clone();
            if now == prev {
                break;
            }
            prev = now;
        }
        prev
    };
    let with = grab(&mpv);
    mpv.set("sub-visibility", "no").unwrap();
    let without = grab(&mpv);
    let truth = diff_bbox(&with, &without, 640, 360).expect("the real render shows text");

    let probe = SubProbe::start_with(16.0 / 9.0, (320, 180), 640, black).unwrap();
    probe.load(&here("ep01.ja.ass")).unwrap();
    let ink = probe.measure(1.5, "今日はいい天気ですね。").unwrap().expect("the probe sees the line").bounds();
    let tol = 0.02;
    assert!((ink.x0 - truth.0).abs() < tol && (ink.x1 - truth.2).abs() < tol, "x: probe {:.3}..{:.3}, real {:.3}..{:.3}", ink.x0, ink.x1, truth.0, truth.2);
    assert!((ink.y0 - truth.1).abs() < tol && (ink.y1 - truth.3).abs() < tol, "y: probe {:.3}..{:.3}, real {:.3}..{:.3}", ink.y0, ink.y1, truth.1, truth.3);
    mpv.close();
}
