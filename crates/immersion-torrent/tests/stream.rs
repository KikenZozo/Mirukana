//! End to end, offline: a `librqbit` seeder on loopback holds a two-file torrent; `TorrentSession` resolves the magnet
//! from that peer (no DHT, no tracker, no Internet), selects a file and streams it over its local HTTP server.

mod common;

use common::*;
use immersion_torrent::{magnet_uri, TorrentError};
use reqwest::header::{CONTENT_RANGE, RANGE};
use reqwest::StatusCode;

#[tokio::test(flavor = "multi_thread")]
async fn a_hash_source_without_file_idx_streams_the_largest_file_with_range_support() {
    let mut f = fixture().await;
    let t = leecher(&mut f).await;

    let hash = t.add_magnet(&magnet_uri(&f.hash.to_uppercase()).unwrap()).await.unwrap();
    assert_eq!(hash, f.hash, "the returned id is the lowercase info-hash");

    let url = t.get_stream_url(&hash, None).await.unwrap();
    assert!(url.starts_with("http://127.0.0.1:") && url.ends_with(&format!("/torrents/{hash}/stream/1")), "largest file = index 1: {url}");
    let c = client_http();

    // whole file: 200, exact bytes
    let r = c.get(&url).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()["accept-ranges"], "bytes");
    assert_eq!(r.bytes().await.unwrap().as_ref(), f.main.as_slice());

    // the other file was not selected: not a single byte of it was requested
    let progress = t.file_progress(&hash).unwrap();
    assert_eq!(progress[0], 0, "a_side.bin must not be downloaded: {progress:?}");
    assert_eq!(progress[1], MAIN_LEN as u64);

    // open-ended range (what Chromium-family players send when seeking)
    let off = 1_500_000usize;
    let r = c.get(&url).header(RANGE, format!("bytes={off}-")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::PARTIAL_CONTENT, "open-ended Range");
    let cr = r.headers().get(CONTENT_RANGE).map(|v| v.to_str().unwrap().to_string());
    assert_eq!(cr.as_deref(), Some(format!("bytes {off}-{}/{MAIN_LEN}", MAIN_LEN - 1).as_str()));
    assert_eq!(r.bytes().await.unwrap().as_ref(), &f.main[off..]);

    t.shutdown().await;
    f.seeder.stop().await;
}

/// WebKit (WebKitGTK on Linux, WKWebView on macOS) probes media with a *closed* range such as `bytes=0-1` and expects a 206.
#[tokio::test(flavor = "multi_thread")]
async fn closed_ranges_are_answered_with_exactly_the_requested_bytes() {
    let mut f = fixture().await;
    let t = leecher(&mut f).await;
    let hash = t.add_magnet(&magnet_uri(&f.hash).unwrap()).await.unwrap();
    let url = t.get_stream_url(&hash, Some(1)).await.unwrap();
    let c = client_http();

    for (a, b) in [(0usize, 1usize), (100, 199), (MAIN_LEN - 10, MAIN_LEN - 1)] {
        let r = c.get(&url).header(RANGE, format!("bytes={a}-{b}")).send().await.unwrap();
        let status = r.status();
        let cr = r.headers().get(CONTENT_RANGE).map(|v| v.to_str().unwrap().to_string());
        let body = r.bytes().await.unwrap();
        assert_eq!(status, StatusCode::PARTIAL_CONTENT, "bytes={a}-{b}");
        assert_eq!(cr.as_deref(), Some(format!("bytes {a}-{b}/{MAIN_LEN}").as_str()), "bytes={a}-{b}");
        assert_eq!(body.as_ref(), &f.main[a..=b], "bytes={a}-{b}");
    }

    // suffix range, unsatisfiable range, HEAD
    let r = c.get(&url).header(RANGE, "bytes=-100").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(r.bytes().await.unwrap().as_ref(), &f.main[MAIN_LEN - 100..]);
    let r = c.get(&url).header(RANGE, format!("bytes={MAIN_LEN}-")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(r.headers()[CONTENT_RANGE], format!("bytes */{MAIN_LEN}").as_str());
    let r = c.head(&url).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()["content-length"], MAIN_LEN.to_string().as_str());

    t.shutdown().await;
    f.seeder.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn file_idx_picks_the_file_and_bad_input_is_refused() {
    let mut f = fixture().await;
    let t = leecher(&mut f).await;
    let hash = t.add_magnet(&magnet_uri(&f.hash).unwrap()).await.unwrap();

    assert!(matches!(t.get_stream_url(&hash, Some(2)).await, Err(TorrentError::InvalidFile(2))));
    assert!(matches!(t.get_stream_url("not-a-hash", None).await, Err(TorrentError::InvalidInfoHash)));
    assert!(matches!(t.get_stream_url(&"0".repeat(40), None).await, Err(TorrentError::NotFound)));

    let url = t.get_stream_url(&hash, Some(0)).await.unwrap();
    assert!(url.ends_with("/stream/0"));
    let body = client_http().get(&url).send().await.unwrap().bytes().await.unwrap();
    assert_eq!(body.len(), SIDE_LEN);
    assert_eq!(t.file_progress(&hash).unwrap()[1], 0, "the main file was not requested");
    t.shutdown().await;
    f.seeder.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_local_server_is_read_only_and_loopback() {
    let mut f = fixture().await;
    let t = leecher(&mut f).await;
    assert!(t.http_addr().ip().is_loopback());
    let c = client_http();
    // management routes are not mounted: a page that probes localhost cannot add or delete torrents
    let base = format!("http://{}", t.http_addr());
    let r = c.post(format!("{base}/torrents")).body(magnet_uri(&"1".repeat(40)).unwrap()).send().await.unwrap();
    assert!(r.status() == StatusCode::NOT_FOUND || r.status() == StatusCode::METHOD_NOT_ALLOWED, "got {}", r.status());

    // DNS rebinding: a request that carries a foreign Host is refused, even for a torrent that exists
    let hash = t.add_magnet(&magnet_uri(&f.hash).unwrap()).await.unwrap();
    let url = t.get_stream_url(&hash, None).await.unwrap();
    let r = c.get(&url).header("Host", "attacker.example").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(c.get(&url).header(RANGE, "bytes=0-1").send().await.unwrap().status(), StatusCode::PARTIAL_CONTENT);
    t.shutdown().await;
    f.seeder.stop().await;
}
