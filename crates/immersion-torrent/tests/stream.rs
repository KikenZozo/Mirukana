//! End to end, offline: a `librqbit` seeder on loopback holds a two-file torrent; `TorrentSession` resolves the magnet
//! from that peer (no DHT, no tracker, no Internet), selects a file and streams it over its local HTTP server.

mod common;

use std::time::Duration;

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

fn files_under(dir: &std::path::Path) -> Vec<(std::path::PathBuf, u64)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(files_under(&p)); } else { out.push((p.clone(), e.metadata().map(|m| m.len()).unwrap_or(0))); }
    }
    out
}

/// The point of streaming: while it plays the data is on the disk, and once the user leaves nothing remains.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_stays_on_the_disk_once_the_user_leaves() {
    let mut f = fixture().await;
    let t = leecher(&mut f).await;
    let hash = t.add_magnet(&magnet_uri(&f.hash).unwrap()).await.unwrap();
    let url = t.get_stream_url(&hash, None).await.unwrap();
    let c = client_http();
    assert_eq!(c.get(&url).send().await.unwrap().bytes().await.unwrap().len(), MAIN_LEN);
    assert!(files_under(&f.leech_dir).iter().map(|(_, n)| n).sum::<u64>() >= MAIN_LEN as u64, "while it plays the data is cached on disk");

    t.forget(&hash).await.unwrap();
    assert!(files_under(&f.leech_dir).is_empty(), "nothing left after forget: {:?}", files_under(&f.leech_dir));
    assert!(t.file_progress(&hash).is_err(), "the source is gone");
    assert_eq!(c.get(&url).send().await.unwrap().status(), StatusCode::NOT_FOUND, "its stream is gone too");
    t.forget(&hash).await.unwrap(); // idempotent
    t.forget_all().await.unwrap();
    t.shutdown().await;
    f.seeder.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_a_source_keeps_only_that_source_on_the_disk() {
    let mut f = fixture().await;
    // a second, different torrent held by the same seeder
    let other_dir = f._dirs.0.path().join("other");
    std::fs::create_dir_all(&other_dir).unwrap();
    // two files, so that the torrent lives in its own sub-folder on the seeder (a single-file torrent would be looked up at its root)
    std::fs::write(other_dir.join("only.bin"), bytes(99, 400_000)).unwrap();
    std::fs::write(other_dir.join("zz_small.bin"), bytes(98, 1000)).unwrap();
    let created = librqbit::create_torrent(&other_dir, librqbit::CreateTorrentOptions { name: None, piece_length: Some(64 * 1024) }).await.unwrap();
    let other_hash = created.info_hash().as_string();
    let h = f.seeder.add_torrent(librqbit::AddTorrent::from_bytes(created.as_bytes().unwrap()), Some(librqbit::AddTorrentOptions { overwrite: true, ..Default::default() })).await.unwrap().into_handle().unwrap();
    h.wait_until_initialized().await.unwrap();
    for _ in 0..100 {
        if h.stats().finished { break; }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(h.stats().finished, "the seeder must own the second torrent");

    let t = leecher(&mut f).await;
    let a = t.add_magnet(&magnet_uri(&f.hash).unwrap()).await.unwrap();
    let url_a = t.get_stream_url(&a, None).await.unwrap();
    assert_eq!(client_http().get(&url_a).send().await.unwrap().bytes().await.unwrap().len(), MAIN_LEN);

    let b = t.add_magnet(&magnet_uri(&other_hash).unwrap()).await.unwrap();
    let url_b = t.get_stream_url(&b, Some(0)).await.unwrap();
    t.retain_only(Some(&b)).await.unwrap(); // what `play_torrent` does once the new source is ready
    assert!(t.file_progress(&a).is_err() && t.file_progress(&b).is_ok());
    assert_eq!(client_http().get(&url_b).send().await.unwrap().bytes().await.unwrap().len(), 400_000);
    assert!(files_under(&f.leech_dir).iter().all(|(p, _)| !p.to_string_lossy().contains("pack")), "the first source's files are deleted");
    t.forget_all().await.unwrap();
    assert!(files_under(&f.leech_dir).is_empty());
    t.shutdown().await;
    f.seeder.stop().await;
}
