//! The whole chain a user triggers by pressing play on a source: a peer holds an MKV (embedded ASS + SRT), the local engine
//! streams it over HTTP, and **libmpv** plays that address: its Range requests, its probing, its seeks, the subtitle text it reports.
//! Skipped (loudly) when libmpv is not installed.

mod common;

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use common::*;
use immersion_mpv::{Event, Mpv, Options};
use immersion_torrent::magnet_uri;

#[tokio::test(flavor = "multi_thread")]
async fn mpv_plays_an_mkv_streamed_from_the_local_engine_and_reports_its_subtitles() {
    if let Err(e) = Mpv::available() {
        eprintln!("SKIPPED: {e}");
        return;
    }
    let clip = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../immersion-mpv/tests/fixtures/clip.mkv")).unwrap();
    let mut f = fixture_with_main(clip.clone()).await;
    let t = leecher(&mut f).await;
    let hash = t.add_magnet(&magnet_uri(&f.hash).unwrap()).await.unwrap();
    let url = t.get_stream_url(&hash, Some(1)).await.unwrap();

    // mpv blocks on its own thread: run it away from the async runtime that serves the stream
    let url2 = url.clone();
    let result = tokio::task::spawn_blocking(move || {
        let (tx, rx) = channel();
        let mpv = Mpv::start(&Options { headless: true, title: None, extra: vec![("pause".into(), "yes".into())], ..Default::default() }, move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        mpv.command(&["loadfile", &url2]).unwrap();
        let mut texts = Vec::new();
        let mut loaded = false;
        let end = Instant::now() + Duration::from_secs(15);
        let mut asked_seek = false;
        while Instant::now() < end && texts.is_empty() {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Event::FileLoaded) => {
                    loaded = true;
                    mpv.command(&["seek", "0.5", "absolute+exact"]).unwrap();
                    asked_seek = true;
                }
                Ok(Event::EndFile { error: Some(m), .. }) => panic!("mpv could not play the stream: {m}"),
                Ok(Event::Property { name, value: Some(v) }) if name == "sub-text" && !v.is_empty() => texts.push(v),
                _ => {}
            }
        }
        mpv.close();
        (loaded, asked_seek, texts)
    })
    .await
    .unwrap();
    assert!(result.0 && result.1, "the file was opened from the stream");
    assert_eq!(result.2, vec!["今日はいい天気ですね。".to_string()], "the ASS line read through the engine's HTTP range responses");
    // only the chosen file was downloaded
    let progress = t.file_progress(&hash).unwrap();
    assert_eq!(progress[0], 0);
    assert_eq!(progress[1], clip.len() as u64);

    t.shutdown().await;
    f.seeder.stop().await;
}
