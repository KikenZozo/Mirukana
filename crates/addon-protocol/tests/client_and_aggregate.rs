use std::time::Duration;

use addon_protocol::*;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn manifest_json(id: &str) -> serde_json::Value {
    json!({
        "id": id, "version": "1.0.0", "name": id, "types": ["series", "movie"],
        "resources": ["stream", "subtitles", "catalog"],
        "catalogs": [{ "type": "series", "id": "top", "name": "Top" }]
    })
}

async fn addon(server: &MockServer, id: &str) -> InstalledAddon {
    InstalledAddon {
        base_url: normalize_base_url(&server.uri()).unwrap(),
        manifest: Manifest::parse(&manifest_json(id).to_string()).unwrap(),
        enabled: true,
    }
}

fn http() -> std::sync::Arc<dyn immersion_platform::HttpClient> {
    std::sync::Arc::new(immersion_platform::ReqwestHttp::new())
}
fn clock() -> std::sync::Arc<dyn immersion_platform::Clock> {
    std::sync::Arc::new(immersion_platform::SystemClock)
}
fn tracker() -> HealthTracker {
    HealthTracker::with_default_backoff(clock())
}

fn fast_client() -> AddonClient {
    AddonClient::new(http(), ClientConfig { timeout: Duration::from_millis(300), max_body_bytes: 64 * 1024 })
}

#[test]
fn base_urls_are_normalized_and_restricted() {
    assert_eq!(normalize_base_url("https://a.example/x/manifest.json").unwrap().as_str(), "https://a.example/x");
    assert_eq!(normalize_base_url(" https://a.example/x/ ").unwrap().as_str(), "https://a.example/x");
    assert!(normalize_base_url("http://127.0.0.1:8080").is_ok());
    assert!(normalize_base_url("http://a.example").is_err()); // plain http to a remote host
    assert!(normalize_base_url("ftp://a.example").is_err());
    assert!(normalize_base_url("https://user:pw@a.example").is_err());
    assert!(normalize_base_url("not a url").is_err());
}

#[tokio::test]
async fn installs_a_valid_manifest() {
    let s = MockServer::start().await;
    Mock::given(method("GET")).and(path("/manifest.json")).respond_with(ResponseTemplate::new(200).set_body_json(manifest_json("com.example.ok"))).mount(&s).await;
    let m = fast_client().manifest(&normalize_base_url(&s.uri()).unwrap()).await.unwrap();
    assert_eq!(m.id, "com.example.ok");
}

#[tokio::test]
async fn rejects_invalid_manifests_and_http_errors() {
    let s = MockServer::start().await;
    Mock::given(method("GET")).and(path("/manifest.json")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "Bad Id"}))).mount(&s).await;
    let err = fast_client().manifest(&normalize_base_url(&s.uri()).unwrap()).await.unwrap_err();
    assert!(matches!(err, ClientError::Manifest(_)), "{err:?}");

    let s2 = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(500)).mount(&s2).await;
    let err = fast_client().manifest(&normalize_base_url(&s2.uri()).unwrap()).await.unwrap_err();
    assert!(matches!(err, ClientError::Status(500)));

    let s3 = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string("<html>not json</html>")).mount(&s3).await;
    let err = fast_client().manifest(&normalize_base_url(&s3.uri()).unwrap()).await.unwrap_err();
    assert!(matches!(err, ClientError::Manifest(_) | ClientError::Malformed(_)), "{err:?}");
}

#[tokio::test]
async fn a_slow_addon_times_out() {
    let s = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)).set_body_json(manifest_json("com.example.slow"))).mount(&s).await;
    let err = fast_client().manifest(&normalize_base_url(&s.uri()).unwrap()).await.unwrap_err();
    assert!(matches!(err, ClientError::Timeout(_)), "{err:?}");
}

#[tokio::test]
async fn oversized_answers_are_refused() {
    let s = MockServer::start().await;
    let big = "x".repeat(200 * 1024);
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "streams": [{ "url": big }] }))).mount(&s).await;
    let err = fast_client().streams(&normalize_base_url(&s.uri()).unwrap(), "series", "anilist:1").await.unwrap_err();
    assert!(matches!(err, ClientError::TooLarge(_)), "{err:?}");
}

#[tokio::test]
async fn malformed_streams_are_dropped_not_fatal() {
    let s = MockServer::start().await;
    Mock::given(method("GET")).and(path("/stream/series/anilist%3A1.json")).respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "streams": [
            { "url": "https://cdn.example/a.mp4", "title": "ok" },
            { "url": 42 },
            "just a string",
            { "title": "no source at all" },
            { "infoHash": "ABCDEF", "fileIdx": 2 }
        ]
    }))).mount(&s).await;
    let p = fast_client().streams(&normalize_base_url(&s.uri()).unwrap(), "series", "anilist:1").await.unwrap();
    assert_eq!(p.items.len(), 2);
    assert_eq!(p.skipped, 3);
    assert!(p.items[0].is_playable());
    assert!(!p.items[1].is_playable());
}

#[tokio::test]
async fn aggregation_deduplicates_by_infohash_and_file_index() {
    let (a, b) = (MockServer::start().await, MockServer::start().await);
    let streams_a = json!({ "streams": [
        { "infoHash": "AABB", "fileIdx": 1, "title": "from a" },
        { "url": "https://cdn.example/same.mp4" }
    ]});
    let streams_b = json!({ "streams": [
        { "infoHash": "aabb", "fileIdx": 1, "title": "dup of a (case-insensitive hash)" },
        { "infoHash": "aabb", "fileIdx": 2, "title": "same torrent, other file" },
        { "url": "https://cdn.example/same.mp4" },
        { "url": "https://cdn.example/other.mp4" }
    ]});
    Mock::given(method("GET")).and(path("/stream/series/anilist%3A9.json")).respond_with(ResponseTemplate::new(200).set_body_json(streams_a)).mount(&a).await;
    Mock::given(method("GET")).and(path("/stream/series/anilist%3A9.json")).respond_with(ResponseTemplate::new(200).set_body_json(streams_b)).mount(&b).await;
    let addons = vec![addon(&a, "com.example.a").await, addon(&b, "com.example.b").await];
    let r = aggregate_streams(&fast_client(), &addons, &tracker(), "series", "anilist:9").await;
    assert_eq!(r.queried, 2);
    assert!(!r.partial());
    assert_eq!(r.items.len(), 4, "{:?}", r.items);
    assert_eq!(r.items[0].addon_id.as_deref(), Some("com.example.a"));
}

#[tokio::test]
async fn one_failing_addon_gives_a_partial_result_and_then_backs_off() {
    let (good, slow, broken) = (MockServer::start().await, MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "streams": [{ "url": "https://cdn.example/ok.mp4" }] }))).mount(&good).await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)).set_body_json(json!({ "streams": [] }))).mount(&slow).await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(503)).mount(&broken).await;
    let addons = vec![
        addon(&good, "com.example.good").await,
        addon(&slow, "com.example.slow").await,
        addon(&broken, "com.example.broken").await,
    ];
    let tracker = HealthTracker::new(Backoff { base: Duration::from_secs(60), max: Duration::from_secs(300) }, clock());
    let client = fast_client();

    let r = aggregate_streams(&client, &addons, &tracker, "series", "anilist:1").await;
    assert_eq!(r.items.len(), 1);
    assert!(r.partial());
    assert_eq!(r.failures.len(), 2);
    assert!(r.failures.iter().any(|f| f.addon_id == "com.example.slow" && f.kind == FailureKind::Timeout));
    assert!(r.failures.iter().any(|f| f.addon_id == "com.example.broken" && f.kind == FailureKind::Http));

    // second call: the two failing addons are skipped (backoff) and not even contacted
    let r2 = aggregate_streams(&client, &addons, &tracker, "series", "anilist:1").await;
    assert_eq!(r2.queried, 1);
    assert_eq!(r2.items.len(), 1);
    assert_eq!(r2.failures.iter().filter(|f| f.kind == FailureKind::BackingOff).count(), 2);
    assert_eq!(slow.received_requests().await.unwrap().len(), 1);
    assert_eq!(broken.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn disabled_addons_and_non_matching_prefixes_are_not_queried() {
    let (off, other) = (MockServer::start().await, MockServer::start().await);
    for s in [&off, &other] {
        Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "streams": [{ "url": "https://cdn.example/x.mp4" }] }))).mount(s).await;
    }
    let mut a_off = addon(&off, "com.example.off").await;
    a_off.enabled = false;
    let mut a_other = addon(&other, "com.example.other").await;
    a_other.manifest.id_prefixes = Some(vec!["kitsu:".into()]);
    let r = aggregate_streams(&fast_client(), &[a_off, a_other], &tracker(), "series", "anilist:1").await;
    assert_eq!(r.queried, 0);
    assert!(r.items.is_empty());
    assert!(off.received_requests().await.unwrap().is_empty());
    assert!(other.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn subtitles_and_catalogs_aggregate_too() {
    let s = MockServer::start().await;
    Mock::given(method("GET")).and(path("/subtitles/movie/tt1.json")).respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "subtitles": [
            { "id": "1", "url": "https://s.example/ja.srt", "lang": "jpn" },
            { "id": "2", "url": "https://s.example/ja.srt", "lang": "jpn" },
            { "id": "3" }
        ]
    }))).mount(&s).await;
    Mock::given(method("GET")).and(path("/catalog/series/top.json")).respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "metas": [{ "id": "a", "type": "series", "name": "A" }, { "id": "a", "type": "series", "name": "A again" }]
    }))).mount(&s).await;
    let addons = vec![addon(&s, "com.example.s").await];
    let t = tracker();
    let subs = aggregate_subtitles(&fast_client(), &addons, &t, "movie", "tt1").await;
    assert_eq!(subs.items.len(), 1);
    assert_eq!(subs.skipped_entries, 1);
    let cat = aggregate_catalog(&fast_client(), &addons, &t, "series", "top").await;
    assert_eq!(cat.items.len(), 1);
}
