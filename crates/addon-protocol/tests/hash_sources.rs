//! Compatibility with addons that answer `GET /stream/{type}/{id}.json` with `infoHash` sources (the Stremio protocol).
//! The response below has the shape such addons really produce: multi-line `name`/`title`, `behaviorHints`, `sources`,
//! hashes in either case, `fileIdx` present or absent. Nothing here depends on any particular addon or URL: the mock
//! server is the addon, and the application only ever learns its address from the user.

use std::sync::Arc;
use std::time::Duration;

use addon_protocol::*;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const HASH_A: &str = "0123456789abcdef0123456789abcdef01234567";
const HASH_B: &str = "89ABCDEF0123456789ABCDEF0123456789ABCDEF";

pub fn response() -> serde_json::Value {
    json!({ "streams": [
        { "name": "Mock\n4k", "title": "Movie.2160p.BluRay.x265\n👤 25 💾 12.4 GB ⚙️ SomeIndexer",
          "infoHash": HASH_A, "fileIdx": 3,
          "behaviorHints": { "bingeGroup": "mock|4k", "filename": "Movie.2160p.BluRay.x265.mkv" },
          "sources": ["tracker:udp://tracker.example:1337/announce", format!("dht:{HASH_A}")] },
        { "name": "Mock\n1080p", "title": "Movie.1080p.WEB\n👤 7 💾 2.1 GB", "infoHash": HASH_B },
        { "name": "Mock\nDirect", "title": "Movie.720p", "url": "https://cdn.example/movie-720p.mp4" },
        { "name": "broken", "infoHash": 12345 },
        { "name": "nothing to play" }
    ]})
}

fn manifest(id: &str) -> serde_json::Value {
    json!({ "id": id, "version": "1.0.0", "name": id, "types": ["movie", "series"], "resources": ["stream"], "catalogs": [] })
}

async fn addon(server: &MockServer, id: &str) -> InstalledAddon {
    InstalledAddon {
        base_url: normalize_base_url(&server.uri()).unwrap(),
        manifest: Manifest::parse(&manifest(id).to_string()).unwrap(),
        enabled: true,
    }
}

fn client() -> AddonClient {
    AddonClient::new(Arc::new(immersion_platform::ReqwestHttp::new()), ClientConfig { timeout: Duration::from_millis(500), max_body_bytes: 64 * 1024 })
}

fn is_valid_hash(h: &str) -> bool {
    h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

#[tokio::test]
async fn info_hash_and_file_idx_are_extracted_and_extra_fields_are_tolerated() {
    let s = MockServer::start().await;
    Mock::given(method("GET")).and(path("/stream/movie/tt1234567.json")).respond_with(ResponseTemplate::new(200).set_body_json(response())).mount(&s).await;

    let parsed = client().streams(&normalize_base_url(&s.uri()).unwrap(), "movie", "tt1234567").await.unwrap();
    assert_eq!(parsed.items.len(), 3, "two hash sources + one direct source");
    assert_eq!(parsed.skipped, 2, "the entry with a numeric infoHash and the one with no address are dropped, and counted");

    let a = &parsed.items[0];
    assert_eq!((a.info_hash.as_deref(), a.file_idx), (Some(HASH_A), Some(3)));
    assert!(!a.is_playable(), "a hash source is not a direct URL");
    assert!(a.title.as_deref().unwrap().contains("12.4 GB"));

    assert_eq!(a.sources, ["tracker:udp://tracker.example:1337/announce".to_string(), format!("dht:{HASH_A}")], "`sources` is kept as the addon wrote it");
    assert!(parsed.items[1].sources.is_empty() && parsed.items[2].sources.is_empty());

    let b = &parsed.items[1];
    assert_eq!((b.info_hash.as_deref(), b.file_idx), (Some(HASH_B), None), "no fileIdx: the player takes the largest file");

    let c = &parsed.items[2];
    assert!(c.is_playable() && c.info_hash.is_none());

    // what the UI sends to the `play_torrent` command is exactly what the protocol says: 40 hex characters + optional index
    for st in parsed.items.iter().filter(|s| s.url.is_none()) {
        assert!(is_valid_hash(st.info_hash.as_deref().unwrap()));
    }
}

#[tokio::test]
async fn two_addons_listing_the_same_file_give_one_source_and_the_hash_case_does_not_matter() {
    let (x, y) = (MockServer::start().await, MockServer::start().await);
    let same = |hash: &str| json!({ "streams": [{ "name": "m", "infoHash": hash, "fileIdx": 3 }] });
    Mock::given(method("GET")).and(path("/stream/movie/tt1234567.json")).respond_with(ResponseTemplate::new(200).set_body_json(same(HASH_A))).mount(&x).await;
    Mock::given(method("GET")).and(path("/stream/movie/tt1234567.json")).respond_with(ResponseTemplate::new(200).set_body_json(same(&HASH_A.to_uppercase()))).mount(&y).await;
    let addons = vec![addon(&x, "com.example.x").await, addon(&y, "com.example.y").await];
    let tracker = HealthTracker::with_default_backoff(Arc::new(immersion_platform::SystemClock));
    let r = aggregate_streams(&client(), &addons, &tracker, "movie", "tt1234567").await;
    assert_eq!(r.queried, 2);
    assert_eq!(r.items.len(), 1, "{:?}", r.items);
    assert_eq!(r.items[0].addon_id.as_deref(), Some("com.example.x"));
}

#[test]
fn a_hash_source_survives_a_round_trip_through_the_ui_json() {
    // `anime_streams` hands the `Stream` objects to the UI as JSON, and the UI sends `infoHash` / `fileIdx` back
    let s: Stream = serde_json::from_value(response()["streams"][0].clone()).unwrap();
    let ui = serde_json::to_value(&s).unwrap();
    assert_eq!(ui["infoHash"], HASH_A);
    assert_eq!(ui["fileIdx"], 3);
    assert_eq!(ui["sources"][0], "tracker:udp://tracker.example:1337/announce", "the UI gets `sources` back to hand to the engine");
    assert!(ui.get("url").is_none());
    let none: Stream = serde_json::from_value(response()["streams"][1].clone()).unwrap();
    assert!(serde_json::to_value(&none).unwrap().get("sources").is_none(), "an empty list is not serialised");
}

#[test]
fn an_absent_file_idx_is_not_file_zero_when_de_duplicating() {
    let mk = |idx: Option<u32>, hash: &str| Stream { info_hash: Some(hash.into()), file_idx: idx, ..Default::default() };
    let key = |s: &Stream| s.dedup_key().unwrap();
    assert_ne!(key(&mk(None, HASH_A)), key(&mk(Some(0), HASH_A)), "largest file != file 0");
    assert_ne!(key(&mk(Some(0), HASH_A)), key(&mk(Some(1), HASH_A)));
    assert_eq!(key(&mk(None, HASH_A)), key(&mk(None, &HASH_A.to_uppercase())), "hash case does not matter");
    assert_eq!(key(&mk(Some(3), HASH_A)), key(&mk(Some(3), &HASH_A.to_uppercase())));
    assert_ne!(key(&mk(None, HASH_A)), key(&mk(None, HASH_B)));
}

#[tokio::test]
async fn the_aggregator_keeps_largest_file_and_file_zero_as_two_sources() {
    let (x, y) = (MockServer::start().await, MockServer::start().await);
    let one = |s: serde_json::Value| json!({ "streams": [s] });
    Mock::given(method("GET")).and(path("/stream/movie/tt1.json")).respond_with(ResponseTemplate::new(200).set_body_json(one(json!({ "infoHash": HASH_A })))).mount(&x).await;
    Mock::given(method("GET")).and(path("/stream/movie/tt1.json")).respond_with(ResponseTemplate::new(200).set_body_json(one(json!({ "infoHash": HASH_A, "fileIdx": 0 })))).mount(&y).await;
    let addons = vec![addon(&x, "com.example.x").await, addon(&y, "com.example.y").await];
    let tracker = HealthTracker::with_default_backoff(Arc::new(immersion_platform::SystemClock));
    let r = aggregate_streams(&client(), &addons, &tracker, "movie", "tt1").await;
    assert_eq!(r.items.len(), 2, "{:?}", r.items);
}
