//! The whole chain, offline: an addon (mock HTTP server) answers `GET /stream/movie/tt1234567.json` with a hash source,
//! `addon-protocol` parses it, and the `infoHash` / `fileIdx` it extracted are played by the local engine over HTTP
//! (200, then `Range` requests). The peer that has the data is a loopback `librqbit` seeder.

mod common;

use std::sync::Arc;
use std::time::Duration;

use addon_protocol::{normalize_base_url, AddonClient, ClientConfig};
use common::*;
use immersion_torrent::magnet_uri_with_sources;
use reqwest::header::{CONTENT_RANGE, RANGE};
use reqwest::StatusCode;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test(flavor = "multi_thread")]
async fn a_hash_source_from_an_addon_is_played_through_the_local_engine() {
    let mut f = fixture().await;

    // the addon lists two sources for the same release: with the right fileIdx, and with none (largest file)
    let addon = MockServer::start().await;
    let body = json!({ "streams": [
        { "name": "mock\n1080p", "title": "episode\n👤 3", "infoHash": f.hash.to_uppercase(), "fileIdx": 1,
          "behaviorHints": { "filename": "b_main.bin" },
          "sources": [format!("dht:{}", f.hash), "tracker:udp://tracker.example:6969/announce", "tracker:http://127.0.0.1:1/announce"] },
        { "name": "mock\nauto", "infoHash": f.hash }
    ]});
    Mock::given(method("GET")).and(path("/stream/movie/tt1234567.json")).respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&addon).await;

    let client = AddonClient::new(Arc::new(immersion_platform::ReqwestHttp::new()), ClientConfig { timeout: Duration::from_secs(5), max_body_bytes: 64 * 1024 });
    let streams = client.streams(&normalize_base_url(&addon.uri()).unwrap(), "movie", "tt1234567").await.unwrap().items;
    assert_eq!(streams.len(), 2);

    let engine = leecher(&mut f).await;
    let c = client_http();
    for (st, expect_idx) in streams.iter().zip([1usize, 1]) {
        // what `play_torrent` does with `infoHash` / `fileIdx`
        let magnet = magnet_uri_with_sources(st.info_hash.as_deref().unwrap(), &st.sources).unwrap();
        assert_eq!(magnet.matches("&tr=").count(), if st.sources.is_empty() { 0 } else { 1 }, "only the public tracker survives the filter: {magnet}");
        let hash = engine.add_magnet(&magnet).await.unwrap();
        let url = engine.get_stream_url(&hash, st.file_idx.map(|i| i as usize)).await.unwrap();
        assert!(url.ends_with(&format!("/stream/{expect_idx}")), "{url}");

        let r = c.get(&url).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.bytes().await.unwrap().as_ref(), f.main.as_slice());

        let r = c.get(&url).header(RANGE, "bytes=1000-1999").send().await.unwrap();
        assert_eq!(r.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(r.headers()[CONTENT_RANGE], format!("bytes 1000-1999/{}", f.main.len()).as_str());
        assert_eq!(r.bytes().await.unwrap().as_ref(), &f.main[1000..2000]);
    }
    engine.shutdown().await;
    f.seeder.stop().await;
}
