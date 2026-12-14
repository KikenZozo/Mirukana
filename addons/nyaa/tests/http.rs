//! The addon through its HTTP interface, with AniList and nyaa.si replaced by local mocks (no network), plus a live check
//! (`--ignored`) against the real services.

use nyaa_addon::{Config, Nyaa};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn serve(cfg: Config) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let app = addon_sdk::router(Nyaa::new(cfg));
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

fn item(title: &str, seeders: u32, hash: &str, cat: &str) -> String {
    format!("<item><title>{title}</title><nyaa:seeders>{seeders}</nyaa:seeders><nyaa:infoHash>{hash}</nyaa:infoHash><nyaa:categoryId>{cat}</nyaa:categoryId><nyaa:size>1.0 GiB</nyaa:size></item>")
}

fn rss(items: &[String]) -> String {
    format!(r#"<rss xmlns:nyaa="https://nyaa.si/xmlns/nyaa" version="2.0"><channel>{}</channel></rss>"#, items.concat())
}

#[tokio::test]
async fn an_episode_is_searched_raws_first_and_batches_and_other_episodes_are_left_out() {
    let anilist = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "Media": { "title": { "romaji": "Sousou no Frieren", "english": "Frieren: Beyond Journey's End", "native": "葬送のフリーレン" }, "synonyms": [] } }
        })))
        .mount(&anilist)
        .await;
    let nyaa = MockServer::start().await;
    let h = |c: char| c.to_string().repeat(40);
    // raw category: one good raw, one batch
    Mock::given(method("GET")).and(path("/")).and(query_param("c", "1_4"))
        .respond_with(ResponseTemplate::new(200).set_body_string(rss(&[
            item("[Raws] Sousou no Frieren - 05 (WEB 1080p)", 12, &h('a'), "1_4"),
            item("[Raws] Sousou no Frieren - 01-28 (BD 1080p)", 99, &h('b'), "1_4"),
        ])))
        .mount(&nyaa).await;
    // all anime: a popular fansub of the right episode, another episode, a dead one, an unrelated show
    Mock::given(method("GET")).and(path("/")).and(query_param("c", "1_0"))
        .respond_with(ResponseTemplate::new(200).set_body_string(rss(&[
            item("[SubsPlease] Sousou no Frieren - 05 (1080p)", 800, &h('c'), "1_2"),
            item("[SubsPlease] Sousou no Frieren - 06 (1080p)", 700, &h('d'), "1_2"),
            item("[Dead] Sousou no Frieren - 05 (480p)", 0, &h('e'), "1_2"),
            item("[Group] Other Show - 05 (1080p)", 500, &h('f'), "1_2"),
            item("[Raws] Sousou no Frieren - 05 (WEB 1080p)", 12, &h('a'), "1_0"),
            item("[Erai-raws] Sousou no Frieren 2nd Season - 05 [1080p][MultiSub]", 600, &h('g'), "1_2"),
        ])))
        .mount(&nyaa).await;

    let base = serve(Config { nyaa: nyaa.uri(), anilist: anilist.uri() }).await;
    let m: serde_json::Value = reqwest::get(format!("{base}/manifest.json")).await.unwrap().json().await.unwrap();
    assert_eq!(m["id"], "local.immersion.nyaa");

    let v: serde_json::Value = reqwest::get(format!("{base}/stream/series/anilist:154587:5.json")).await.unwrap().json().await.unwrap();
    let streams = v["streams"].as_array().unwrap();
    let hashes: Vec<&str> = streams.iter().map(|s| s["infoHash"].as_str().unwrap()).collect();
    assert_eq!(hashes, [h('a'), h('c')], "raw first, then the fansub; no batch, no other episode, no dead torrent, no other show: {streams:?}");
    assert_eq!(streams[0]["name"], "Nyaa · RAW · 1080p");
    assert_eq!(streams[1]["name"], "Nyaa · sub · 1080p");
    assert_eq!(streams[0]["seeders"], 12);
    assert!(streams[0]["sources"].as_array().unwrap().len() >= 3);

    // an id the addon does not speak: an empty list, not an error
    let v: serde_json::Value = reqwest::get(format!("{base}/stream/series/kitsu:1:2.json")).await.unwrap().json().await.unwrap();
    assert_eq!(v["streams"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn nyaa_being_down_is_an_empty_list_not_an_error() {
    let anilist = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": { "Media": { "title": { "romaji": "Show" }, "synonyms": [] } } })))
        .mount(&anilist).await;
    let nyaa = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(503)).mount(&nyaa).await;
    let base = serve(Config { nyaa: nyaa.uri(), anilist: anilist.uri() }).await;
    let r = reqwest::get(format!("{base}/stream/series/anilist:1:1.json")).await.unwrap();
    assert!(r.status().is_success());
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["streams"].as_array().unwrap().len(), 0);
}

/// Real AniList + real nyaa.si: `cargo test -p nyaa-addon --test http -- --ignored --nocapture`.
#[tokio::test]
#[ignore]
async fn live_a_real_episode_is_found() {
    let base = serve(Config::default()).await;
    let v: serde_json::Value = reqwest::get(format!("{base}/stream/series/anilist:154587:5.json")).await.unwrap().json().await.unwrap();
    let streams = v["streams"].as_array().unwrap();
    for s in streams.iter().take(8) {
        println!("{} | {}", s["name"], s["title"].as_str().unwrap().replace('\n', " | "));
    }
    assert!(!streams.is_empty(), "no stream found for Frieren episode 5");
    assert!(streams.iter().all(|s| s["infoHash"].as_str().unwrap().len() == 40));
}
