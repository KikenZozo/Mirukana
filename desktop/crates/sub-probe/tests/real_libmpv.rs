//! The probe against the real libmpv/libass. Skipped (loudly) when libmpv is not installed.
//! Ground truth: the same line rendered over the real HEVC clip and compared with the subtitle hidden (measured once by hand
//! with the software renderer: top-centred bold line at (106,23)–(508,65) in a 640×360 picture).

use std::path::PathBuf;

use mirukana_sub_probe::{char_boxes, ProbeCue, ProbeJob, ProbeWorker, SubLook, SubProbe};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join(name)
}

fn probe() -> Option<SubProbe> {
    match SubProbe::start(16.0 / 9.0, (320, 180), 640) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("SKIPPED: {e}");
            None
        }
    }
}

#[test]
fn an_ass_line_is_found_where_libass_draws_it() {
    let Some(p) = probe() else { return };
    p.load(&fixture("ja.ass")).unwrap();
    let ink = p.measure(1.0, "今日はいい天気ですね。").unwrap().expect("the line has ink");
    assert_eq!(ink.rows.len(), 1);
    let b = ink.bounds();
    let (x0, y0, x1, y1) = (b.x0 * 640.0, b.y0 * 360.0, b.x1 * 640.0, b.y1 * 360.0);
    // The exact extent depends on the installed Japanese font (the real-render comparison is in `ground_truth.rs`):
    // here only what the ASS file fixes — `\an8` centres the line horizontally and pins it near the top of the picture.
    assert!(((x0 + x1) / 2.0 - 320.0).abs() <= 25.0, "x {x0}..{x1}");
    assert!(x1 - x0 > 200.0 && x1 - x0 < 560.0, "x {x0}..{x1}");
    assert!(y0 > 10.0 && y0 < 40.0 && y1 > 40.0 && y1 < 90.0, "y {y0}..{y1}");
    // 11 full-width characters: every box about a 11th of the width, inside the picture
    let boxes = char_boxes("今日はいい天気ですね。", &ink);
    assert_eq!(boxes.len(), 11);
    assert!(boxes.iter().all(|(_, r)| r.x0 >= 0.0 && r.x1 <= 1.0 && r.height() > 0.05));
    p.close();
}

#[test]
fn a_two_line_cue_gives_two_rows_at_the_bottom() {
    let Some(p) = probe() else { return };
    p.load(&fixture("ja.ass")).unwrap();
    let ink = p.measure(2.0, "猫が好きです。\n二行目").unwrap().expect("the line has ink");
    assert_eq!(ink.rows.len(), 2, "{:?}", ink.rows);
    assert!(ink.rows[0].y1 <= ink.rows[1].y0 + 0.01);
    assert!(ink.bounds().y0 > 0.5, "bottom-centred (an2) cue sits in the lower half: {:?}", ink.bounds());
    let boxes = char_boxes("猫が好きです。\n二行目", &ink);
    assert_eq!(boxes.len(), 10);
    p.close();
}

#[test]
fn an_srt_line_is_measured_too_and_a_missing_line_gives_nothing() {
    let Some(p) = probe() else { return };
    p.load(&fixture("en.srt")).unwrap();
    let ink = p.measure(2.0, "I like cats.").unwrap().expect("the line has ink");
    assert!(ink.bounds().y0 > 0.6, "an SRT line is at the bottom: {:?}", ink.bounds());
    // after the last cue there is no such line
    assert!(p.measure(10.0, "I like cats.").unwrap().is_none());
    p.close();
}

#[test]
fn the_same_line_gives_the_same_boxes_twice_and_after_a_seek_elsewhere() {
    let Some(p) = probe() else { return };
    p.load(&fixture("ja.ass")).unwrap();
    let a = p.measure(1.0, "今日はいい天気ですね。").unwrap().unwrap();
    let _ = p.measure(2.0, "猫が好きです。\n二行目").unwrap();
    let b = p.measure(1.0, "今日はいい天気ですね。").unwrap().unwrap();
    assert_eq!(a, b);
    p.close();
}

#[test]
fn the_worker_measures_every_line_in_the_background_playhead_first() {
    if SubProbe::start(16.0 / 9.0, (320, 180), 640).is_err() {
        eprintln!("SKIPPED: no libmpv");
        return;
    }
    let w = ProbeWorker::spawn();
    let job = w.start(ProbeJob {
        sub_file: fixture("ja.ass"),
        aspect: 16.0 / 9.0,
        video_size: (320, 180),
        look: SubLook::original(),
        cues: vec![
            ProbeCue { idx: 0, time: 1.0, text: "今日はいい天気ですね。".into() },
            ProbeCue { idx: 1, time: 2.0, text: "猫が好きです。\n二行目".into() },
        ],
    });
    w.focus(1);
    let mut got: Vec<(usize, bool)> = Vec::new();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while got.len() < 2 && std::time::Instant::now() < end {
        for r in w.poll() {
            let m = r.expect("no error");
            assert_eq!(m.job, job);
            got.push((m.idx, m.ink.is_some()));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0].0, 1, "the line under the playhead comes first");
    assert!(got.iter().all(|(_, ink)| *ink));
}
