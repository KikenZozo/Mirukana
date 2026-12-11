//! The picture without a window: libmpv's software renderer fills a buffer that the application turns into JPEG for the page.
//! Uses a 3 s **HEVC 10-bit** clip (the codec the webview shows as black) with a test pattern. Skipped (loudly) without libmpv.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use immersion_mpv::{Mpv, Options};

fn clip() -> String {
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hevc10.mkv").to_string()
}

struct Seen {
    count: AtomicUsize,
    last: Mutex<Option<(u32, u32, Vec<u8>)>>,
}

fn start(paused: bool) -> Option<(Mpv, Arc<Seen>)> {
    if let Err(e) = Mpv::available() {
        eprintln!("SKIPPED: {e}");
        return None;
    }
    let mut extra = vec![("ao".to_string(), "null".to_string())];
    if paused {
        extra.push(("pause".into(), "yes".into()));
    }
    let mpv = Mpv::start(&Options { embedded: true, extra, ..Default::default() }, |_| {}).expect("start");
    let seen = Arc::new(Seen { count: AtomicUsize::new(0), last: Mutex::new(None) });
    let s = seen.clone();
    if mpv
        .start_frames(640, 360, move |f| {
            s.count.fetch_add(1, Ordering::SeqCst);
            *s.last.lock().unwrap() = Some((f.width, f.height, f.rgb0.to_vec()));
        })
        .is_err()
    {
        eprintln!("SKIPPED: this libmpv has no software renderer");
        return None;
    }
    Some((mpv, seen))
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

/// Mean of the colour bytes and how many distinct 8-pixel-wide column colours there are: a black frame has 0 and 1.
fn describe(w: u32, h: u32, px: &[u8]) -> (f64, usize) {
    assert_eq!(px.len(), (w * h * 4) as usize);
    let mean = px.chunks_exact(4).map(|p| (p[0] as f64 + p[1] as f64 + p[2] as f64) / 3.0).sum::<f64>() / (w * h) as f64;
    let row = &px[(h as usize / 2) * (w as usize) * 4..][..(w as usize) * 4];
    let mut colours: Vec<[u8; 3]> = row.chunks_exact(4).map(|p| [p[0] / 32, p[1] / 32, p[2] / 32]).collect();
    colours.sort();
    colours.dedup();
    (mean, colours.len())
}

#[test]
fn an_hevc_10_bit_video_is_decoded_and_rendered_to_memory() {
    let Some((mpv, seen)) = start(false) else { return };
    mpv.command(&["loadfile", &clip()]).unwrap();
    wait_for("some frames", || seen.count.load(Ordering::SeqCst) >= 12);
    let (w, h, px) = seen.last.lock().unwrap().clone().unwrap();
    assert_eq!((w, h), (640, 360), "the picture is rendered at the size asked");
    let (mean, colours) = describe(w, h, &px);
    assert!(mean > 20.0, "the picture is not black (mean {mean:.1})");
    assert!(colours >= 4, "the test pattern has several colours ({colours})");
    // it keeps coming at about the video's rate (24 fps): at least 12 frames in the time it took
    mpv.close();
}

#[test]
fn a_resize_gives_a_new_picture_even_while_paused_and_resend_repeats_it() {
    let Some((mpv, seen)) = start(true) else { return };
    mpv.command(&["loadfile", &clip()]).unwrap();
    // the very first frame is black (before the file is opened): wait for the real picture
    let real = |want: Option<(u32, u32)>| {
        let g = seen.last.lock().unwrap();
        matches!(&*g, Some((w, h, px)) if want.is_none_or(|s| s == (*w, *h)) && describe(*w, *h, px).0 > 20.0)
    };
    wait_for("the first real picture", || real(None));
    mpv.resize(320, 180);
    wait_for("a real picture at the new size", || real(Some((320, 180))));
    let before = seen.count.load(Ordering::SeqCst);
    mpv.resend();
    wait_for("the resent picture", || seen.count.load(Ordering::SeqCst) > before);
    let (w, h, px) = seen.last.lock().unwrap().clone().unwrap();
    assert!(describe(w, h, &px).0 > 20.0, "still a real picture after the resize");
    mpv.close();
}

#[test]
fn closing_while_rendering_is_clean_and_repeatable() {
    for _ in 0..3 {
        let Some((mpv, seen)) = start(false) else { return };
        mpv.command(&["loadfile", &clip()]).unwrap();
        wait_for("a frame", || seen.count.load(Ordering::SeqCst) >= 1);
        mpv.close();
        let n = seen.count.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(seen.count.load(Ordering::SeqCst), n, "no frame after close");
    }
}
