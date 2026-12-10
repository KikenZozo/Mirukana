//! CA3 (first run: empty, no network) and T9 (invalid / slow / malformed addons).

use std::time::Duration;

mod common;

use addon_protocol::{AddonClient, ClientConfig, FailureKind};
use immersion_core::store::Ctx;
use immersion_core::{AddonError, AddonManager};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn manifest(id: &str) -> serde_json::Value {
    json!({ "id": id, "version": "1.0.0", "name": id, "types": ["series"], "resources": ["stream", "subtitles"] })
}

fn manager(db: Ctx) -> AddonManager {
    AddonManager::new(db, AddonClient::new(common::http(), ClientConfig { timeout: Duration::from_millis(400), max_body_bytes: 64 * 1024 }))
}

#[tokio::test]
async fn ca3_first_run_has_no_addon_and_makes_no_request() {
    let db = common::mem().await;
    let m = manager(db.clone());
    assert!(m.list().await.unwrap().is_empty());
    assert!(m.installed().await.unwrap().is_empty());
    assert!(immersion_core::library::Library::new(db.clone()).is_empty(1).await.unwrap());

    // querying with nothing installed is a no-op, not a failure
    let agg = m.streams("series", "anilist:1").await.unwrap();
    assert_eq!(agg.queried, 0);
    assert!(agg.items.is_empty());
}

#[tokio::test]
async fn ca3_restarting_the_app_never_contacts_installed_addons() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/manifest.json")).respond_with(ResponseTemplate::new(200).set_body_json(manifest("com.example.a"))).mount(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let db_file = dir.path().join("db.sqlite3");
    {
        let db = common::file(&db_file).await;
        manager(db).install(&server.uri()).await.unwrap(); // the one explicit action
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // "restart": a new process opens the same database and lists the addons
    let db = common::file(&db_file).await;
    let m = manager(db);
    let list = m.list().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "com.example.a");
    assert_eq!(server.received_requests().await.unwrap().len(), 1, "no request without an explicit action");
}

#[tokio::test]
async fn invalid_addons_are_refused_and_nothing_is_stored() {
    let db = common::mem().await;
    let m = manager(db);

    // invalid manifest
    let bad = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "BAD", "version": "x" }))).mount(&bad).await;
    assert!(matches!(m.install(&bad.uri()).await, Err(AddonError::Client(_))));

    // not an addon at all
    let html = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string("<html></html>")).mount(&html).await;
    assert!(m.install(&html.uri()).await.is_err());

    // not found / unreachable / remote plain http / not a URL
    let gone = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(404)).mount(&gone).await;
    assert!(m.install(&gone.uri()).await.is_err());
    assert!(m.install("http://127.0.0.1:1").await.is_err());
    assert!(m.install("http://addons.example.org").await.is_err());
    assert!(m.install("hello").await.is_err());

    assert!(m.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn an_addon_that_times_out_cannot_be_installed_and_does_not_block() {
    let db = common::mem().await;
    let m = manager(db);
    let slow = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)).set_body_json(manifest("com.example.slow"))).mount(&slow).await;
    let started = std::time::Instant::now();
    assert!(m.install(&slow.uri()).await.is_err());
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn t9_timeouts_and_malformed_streams_give_a_partial_state() {
    let db = common::mem().await;
    let m = manager(db);
    let (good, slow, junk) = (MockServer::start().await, MockServer::start().await, MockServer::start().await);
    for (s, id) in [(&good, "com.example.good"), (&slow, "com.example.slow"), (&junk, "com.example.junk")] {
        Mock::given(method("GET")).and(path("/manifest.json")).respond_with(ResponseTemplate::new(200).set_body_json(manifest(id))).mount(s).await;
        m.install(&s.uri()).await.unwrap();
    }
    Mock::given(method("GET")).and(path("/stream/series/anilist%3A5.json")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "streams": [{ "url": "https://cdn.example/ok.mp4", "title": "ok" }] }))).mount(&good).await;
    Mock::given(method("GET")).and(path("/stream/series/anilist%3A5.json")).respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)).set_body_json(json!({ "streams": [] }))).mount(&slow).await;
    Mock::given(method("GET")).and(path("/stream/series/anilist%3A5.json")).respond_with(ResponseTemplate::new(200).set_body_string("{ \"streams\": 12 }")).mount(&junk).await;

    let agg = m.streams("series", "anilist:5").await.unwrap();
    assert_eq!(agg.items.len(), 1, "the good addon still answers");
    assert!(agg.partial());
    assert!(agg.failures.iter().any(|f| f.addon_id == "com.example.slow" && f.kind == FailureKind::Timeout));
    assert!(agg.failures.iter().any(|f| f.addon_id == "com.example.junk" && f.kind == FailureKind::Malformed));

    // the health shows up in the addon list (what the Addons screen displays)
    let list = m.list().await.unwrap();
    let slow_view = list.iter().find(|a| a.id == "com.example.slow").unwrap();
    assert!(slow_view.last_error.is_some());
    assert!(slow_view.consecutive_failures >= 1);
    let good_view = list.iter().find(|a| a.id == "com.example.good").unwrap();
    assert!(good_view.last_error.is_none());
}

#[tokio::test]
async fn enable_disable_remove() {
    let db = common::mem().await;
    let m = manager(db);
    let s = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_json(manifest("com.example.a"))).mount(&s).await;
    m.install(&s.uri()).await.unwrap();
    m.set_enabled("com.example.a", false).await.unwrap();
    assert!(!m.list().await.unwrap()[0].enabled);
    let before = s.received_requests().await.unwrap().len();
    assert_eq!(m.streams("series", "x").await.unwrap().queried, 0, "disabled addons are not queried");
    assert_eq!(s.received_requests().await.unwrap().len(), before);
    m.remove("com.example.a").await.unwrap();
    assert!(m.list().await.unwrap().is_empty());
    assert!(matches!(m.remove("com.example.a").await, Err(AddonError::Unknown(_))));
}

#[tokio::test]
async fn an_addon_written_with_the_sdk_installs_and_serves_streams() {
    use addon_sdk::{router, Addon};
    struct Mini;
    impl Addon for Mini {
        fn manifest(&self) -> addon_protocol::Manifest {
            addon_protocol::Manifest::parse(r#"{"id":"com.example.mini","version":"0.1.0","name":"Mini","types":["series"],"resources":["stream"]}"#).unwrap()
        }
        async fn streams(&self, _k: &str, _i: &str) -> Vec<addon_protocol::Stream> {
            vec![addon_protocol::Stream { name: None, title: Some("t".into()), url: Some("https://cdn.example/m.mp4".into()), info_hash: None, file_idx: None, addon_id: None, ..Default::default() }]
        }
    }
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router(Mini)).await.unwrap() });

    let m = manager(common::mem().await);
    m.install(&format!("http://{addr}/manifest.json")).await.unwrap();
    let agg = m.streams("series", "anything").await.unwrap();
    assert_eq!(agg.items.len(), 1);
    assert!(agg.items[0].is_playable());
}
