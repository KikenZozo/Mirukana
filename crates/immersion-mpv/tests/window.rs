//! The part `headless.rs` cannot show: libmpv opening its **own native window** and playing in it. Needs an X display
//! (CI: Xvfb; locally: `xvfb-run -a cargo test -p immersion-mpv --test window`). Skipped, loudly, without libmpv, a display or `xwininfo`.
#![cfg(all(unix, not(target_os = "macos")))]

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use immersion_mpv::{Event, Mpv, Options};

#[test]
fn opens_a_native_window_with_the_requested_title_and_plays_in_it() {
    if let Err(e) = Mpv::available() {
        eprintln!("SKIPPED: {e}");
        return;
    }
    if std::env::var_os("DISPLAY").is_none() {
        eprintln!("SKIPPED: no X display");
        return;
    }
    if std::process::Command::new("xwininfo").arg("-version").output().is_err() {
        eprintln!("SKIPPED: xwininfo not installed");
        return;
    }
    let title = format!("Immersion window test {}", std::process::id());
    let (tx, rx) = channel();
    let mpv = Mpv::start(&Options { headless: false, title: Some(title.clone()), ..Default::default() }, move |e| {
        let _ = tx.send(e);
    })
    .expect("start");
    mpv.command(&["loadfile", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/clip.mkv")]).unwrap();

    // the clock moves: the picture is really being decoded and presented
    let mut times = Vec::new();
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end && times.last().is_none_or(|t: &f64| *t < 0.5) {
        if let Ok(Event::Property { name, value: Some(v) }) = rx.recv_timeout(Duration::from_millis(200)) {
            if name == "time-pos" {
                times.push(v.parse().unwrap_or(0.0));
            }
        }
    }
    assert!(times.last().copied().unwrap_or(0.0) >= 0.5, "playback did not advance: {times:?}");

    let tree = String::from_utf8_lossy(&std::process::Command::new("xwininfo").args(["-root", "-tree"]).output().unwrap().stdout).to_string();
    let found = tree.lines().find(|l| l.contains(&title));
    println!("window: {found:?}");
    mpv.close();
    assert!(found.is_some(), "no native window titled {title:?} among:\n{tree}");
}
