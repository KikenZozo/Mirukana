//! Runs the real libmpv without a window or sound against a 17 KB MKV that has an embedded **ASS** Japanese track and an
//! embedded SRT English track: the case the browser's player cannot handle. Skipped (loudly) when libmpv is not installed.

use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use immersion_mpv::{Event, Mpv, Options};

fn clip() -> String {
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/clip.mkv").to_string()
}

fn start() -> Option<(Mpv, Receiver<Event>)> {
    if let Err(e) = Mpv::available() {
        eprintln!("SKIPPED: {e}");
        return None;
    }
    let (tx, rx) = channel();
    let mpv = Mpv::start(&Options { headless: true, extra: vec![("pause".into(), "yes".into())], ..Default::default() }, move |e| {
        let _ = tx.send(e);
    })
    .expect("start");
    Some((mpv, rx))
}

/// Waits for an event matching `f`, up to 10 s.
fn wait<T>(rx: &Receiver<Event>, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) {
            if let Some(t) = f(&e) {
                return t;
            }
        }
    }
    panic!("timed out waiting for {what}");
}

fn prop(name: &'static str, want: impl Fn(&str) -> bool + 'static) -> impl FnMut(&Event) -> Option<String> {
    move |e| match e {
        Event::Property { name: n, value: Some(v) } if *n == name && want(v) => Some(v.clone()),
        _ => None,
    }
}

#[test]
fn plays_an_mkv_and_reports_embedded_tracks_and_the_text_of_the_current_ass_line() {
    let Some((mpv, rx)) = start() else { return };
    mpv.command(&["loadfile", &clip()]).unwrap();
    wait(&rx, "file loaded", |e| matches!(e, Event::FileLoaded).then_some(()));

    // the track list is JSON: one video track and two subtitle tracks, with their languages
    let tracks = wait(&rx, "track-list", prop("track-list", |v| v.contains("\"sub\"")));
    let tracks: serde_json::Value = serde_json::from_str(&tracks).expect("track-list is JSON");
    let subs: Vec<(String, String)> = tracks.as_array().unwrap().iter().filter(|t| t["type"] == "sub").map(|t| (t["id"].to_string(), t["lang"].as_str().unwrap_or("").to_string())).collect();
    assert_eq!(subs, vec![("1".to_string(), "jpn".to_string()), ("2".to_string(), "eng".to_string())]);
    // slang=ja,jpn: the Japanese track was selected on its own, no choice needed
    assert_eq!(mpv.get("sid").as_deref(), Some("1"));

    // seek into the first line, show the frame: sub-text is the line WITHOUT ASS override tags
    mpv.command(&["seek", "0.5", "absolute+exact"]).unwrap();
    let text = wait(&rx, "first line", prop("sub-text", |v| v.contains("今日")));
    assert_eq!(text, "今日はいい天気ですね。", "no {{\\an8\\b1}} in the text");

    // second line has a hard line break and italics in ASS
    mpv.command(&["seek", "2.0", "absolute+exact"]).unwrap();
    let text = wait(&rx, "second line", prop("sub-text", |v| v.contains("猫")));
    assert_eq!(text, "猫が好きです。\n二行目");

    // a second subtitle track can be shown at the same time (the translation overlay's offline source)
    mpv.set("secondary-sid", "2").unwrap();
    mpv.command(&["seek", "0.5", "absolute+exact"]).unwrap();
    assert_eq!(wait(&rx, "secondary line", prop("secondary-sub-text", |v| v.contains("weather"))), "Nice weather, isn't it?");
    assert!(mpv.get("duration").unwrap().parse::<f64>().unwrap() > 3.0);

    // text drawn over the video (the machine translation) and removed again; the secondary line can be hidden
    mpv.command(&["osd-overlay", "1", "ass-events", "{\\an8\\fs22\\bord2}Il fait beau, n'est-ce pas ?"]).unwrap();
    mpv.command(&["osd-overlay", "1", "ass-events", ""]).unwrap();
    mpv.set("secondary-sub-visibility", "no").unwrap();
    assert_eq!(mpv.get("secondary-sub-visibility").as_deref(), Some("no"));
}

#[test]
fn pause_speed_loop_and_external_subtitles_are_driven_by_properties_and_commands() {
    let Some((mpv, rx)) = start() else { return };
    mpv.command(&["loadfile", &clip()]).unwrap();
    wait(&rx, "file loaded", |e| matches!(e, Event::FileLoaded).then_some(()));
    assert_eq!(mpv.get("pause").as_deref(), Some("yes"));
    mpv.set("pause", "no").unwrap();
    wait(&rx, "pause=no", prop("pause", |v| v == "no"));
    let t = wait(&rx, "time advancing", prop("time-pos", |v| v.parse::<f64>().is_ok_and(|t| t > 0.2)));
    assert!(t.parse::<f64>().unwrap() < 4.0);
    mpv.set("speed", "0.5").unwrap();
    wait(&rx, "speed", prop("speed", |v| v.starts_with("0.5")));

    // A-B loop as the interface does it
    mpv.set("ab-loop-a", "0.5").unwrap();
    mpv.set("ab-loop-b", "1.0").unwrap();
    wait(&rx, "loop b", prop("ab-loop-b", |v| v.starts_with("1.0")));

    // an external subtitle file added at run time becomes a track
    let dir = std::env::temp_dir().join(format!("immersion-mpv-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let srt = dir.join("extra.srt");
    std::fs::write(&srt, "1\n00:00:00,100 --> 00:00:01,900\n追加の字幕\n").unwrap();
    mpv.command(&["sub-add", srt.to_str().unwrap(), "select", "extra", "ja"]).unwrap();
    wait(&rx, "external track", prop("track-list", |v| v.contains("extra.srt") || v.contains("\"external\":true")));
    mpv.set("ab-loop-a", "no").unwrap();
    mpv.set("ab-loop-b", "no").unwrap();
    mpv.set("pause", "yes").unwrap();
    mpv.command(&["seek", "0.5", "absolute+exact"]).unwrap();
    wait(&rx, "external line", prop("sub-text", |v| v.contains("追加")));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_file_that_cannot_be_played_is_an_error_event_and_close_is_clean() {
    let Some((mpv, rx)) = start() else { return };
    mpv.command(&["loadfile", "/nonexistent/video.mkv"]).unwrap();
    let err = wait(&rx, "end of file with an error", |e| match e {
        Event::EndFile { error: Some(m), .. } => Some(m.clone()),
        _ => None,
    });
    assert!(!err.is_empty());
    assert!(mpv.command(&["seek", "x", "bogus"]).is_err() || mpv.set("no-such-property", "1").is_err(), "bad input is an error, not a crash");
    mpv.close();
    wait(&rx, "shutdown", |e| matches!(e, Event::Shutdown).then_some(()));
    assert!(matches!(mpv.command(&["stop"]), Err(immersion_mpv::MpvError::Closed)), "after close, commands are refused");
    assert_eq!(mpv.get("pause"), None);
    mpv.close(); // idempotent
}

#[test]
fn without_libmpv_the_answer_is_an_error_not_a_crash() {
    // always true here or there: availability is a Result the caller branches on
    match Mpv::available() {
        Ok(()) => eprintln!("libmpv present"),
        Err(e) => assert!(e.to_string().contains("libmpv")),
    }
}

/// A folder offered to the loader that holds something which is not a library must not stop the system copy from being used.
#[test]
fn a_search_folder_with_a_broken_file_falls_back_to_the_system_library() {
    let Ok(()) = immersion_mpv::Mpv::available() else {
        eprintln!("SKIPPED: libmpv is not installed");
        return;
    };
    let dir = std::env::temp_dir().join(format!("mpv-search-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for n in ["libmpv.so.2", "libmpv.so.1", "libmpv.so", "libmpv.2.dylib", "libmpv.dylib", "libmpv-2.dll", "mpv-2.dll", "libmpv.dll", "mpv-1.dll"] {
        std::fs::write(dir.join(n), b"not a library").unwrap();
    }
    immersion_mpv::add_search_dir(&dir);
    immersion_mpv::add_search_dir(&dir); // twice: no duplicate, no failure
    let r = immersion_mpv::Mpv::available();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(r.is_ok(), "{r:?}");
}
