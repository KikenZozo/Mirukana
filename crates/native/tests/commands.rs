//! T1: the command layer. Every existing command goes through `App::invoke(command, json) -> json`, unchanged in behaviour.

use licensing::{issue, KeyPair, LicensePayload, Plan};
use serde_json::{json, Value};

const NOW: i64 = 1_800_000_000;

fn kp() -> KeyPair {
    KeyPair::from_secret_bytes([11u8; 32])
}

/// The id mapping service is never the real one in a test: this address refuses the connection at once.
const NO_ID_MAP: &str = "http://127.0.0.1:1";

async fn app() -> (immersion_native::AppState, tempfile::TempDir) {
    app_with_id_map(NO_ID_MAP).await
}

async fn app_with_id_map(endpoint: &str) -> (immersion_native::AppState, tempfile::TempDir) {
    app_with(endpoint, NO_TRANSLATE).await
}

/// The translation service is never the real one in a test either.
const NO_TRANSLATE: &str = "http://127.0.0.1:1";

async fn app_with(id_map: &str, translate: &str) -> (immersion_native::AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut config = immersion_commands::Config::new(kp().public_bytes(), "test-install".into());
    config.id_map_endpoint = id_map.to_string();
    config.translate_endpoint = translate.to_string();
    let state = immersion_native::boot_with(
        dir.path(),
        config,
        std::sync::Arc::new(immersion_platform::ReqwestHttp::new()),
        std::sync::Arc::new(immersion_native::OffsetClock::starting_at(NOW)),
        std::sync::Arc::new(immersion_platform::NoopEventSink),
    )
    .await
    .unwrap();
    (state, dir)
}

async fn call(app: &immersion_native::AppState, cmd: &str, args: Value) -> Result<Value, String> {
    app.invoke(cmd, &args.to_string()).await.map(|s| serde_json::from_str(&s).unwrap())
}

#[tokio::test]
async fn first_run_status_lists_core_and_locked_features_and_nothing_else() {
    let (app, _d) = app().await;
    let st = call(&app, "app_status", json!({})).await.unwrap();
    assert_eq!(st["license"]["state"], "none");
    assert_eq!(st["core_features"].as_array().unwrap().len(), 12);
    assert!(st["features"].as_array().unwrap().iter().all(|f| f["enabled"] == false));
    assert!(st["support_notice"]["fr"].as_str().unwrap().contains("Vous n'achetez pas de contenu"));
    assert_eq!(call(&app, "addons_list", json!({})).await.unwrap(), json!([]));
    assert_eq!(call(&app, "library_items", json!({})).await.unwrap(), json!([]));
    let d = call(&app, "dict_status", json!({})).await.unwrap();
    assert!(d["installed"].is_null());
}

#[tokio::test]
async fn unknown_commands_and_bad_payloads_are_plain_errors() {
    let (app, _d) = app().await;
    assert!(call(&app, "nope", json!({})).await.unwrap_err().contains("unknown command"));
    assert!(app.invoke("addon_install", "not json").await.unwrap_err().contains("invalid payload"));
    assert!(call(&app, "addon_install", json!({})).await.unwrap_err().contains("missing argument `url`"));
    assert_eq!(app.invoke("addons_list", "").await.unwrap(), "[]", "an empty payload is an empty object");
}

#[tokio::test]
async fn licence_commands_verify_offline_store_and_lock_features() {
    let (app, _d) = app().await;
    let token = issue(&kp(), &LicensePayload { v: 1, license_id: "L".into(), plan: Plan::SupporterLifetime, issued_at: 0, expires_at: None, machine_ids: vec![] });
    // check_license verifies without storing
    assert_eq!(call(&app, "check_license", json!({ "token": token })).await.unwrap()["state"], "active");
    assert_eq!(call(&app, "check_license", json!({ "token": "IMS1.garbage.sig" })).await.unwrap()["state"], "invalid");
    assert_eq!(call(&app, "app_status", json!({})).await.unwrap()["license"]["state"], "none");
    // activation stores it and unlocks a Supporter command
    assert_eq!(call(&app, "profile_create", json!({ "name": "A" })).await.unwrap_err(), "supporter_feature:multiple_profiles");
    assert_eq!(call(&app, "license_activate", json!({ "token": token })).await.unwrap()["license"]["state"], "active");
    assert_eq!(call(&app, "profile_create", json!({ "name": "A", "jlptLevel": 3 })).await.unwrap()["name"], "A");
    assert!(call(&app, "license_activate", json!({ "token": "garbage" })).await.is_err());
    assert_eq!(call(&app, "license_deactivate", json!({})).await.unwrap()["license"]["state"], "none");
}

#[tokio::test]
async fn dictionary_flashcards_backup_and_stats_work_through_invoke() {
    let (app, _d) = app().await;
    let dict = r#"{"words":[{"id":1,"kanji":[{"common":true,"text":"日本語"}],"kana":[{"text":"にほんご"}],"sense":[{"partOfSpeech":["n"],"gloss":[{"lang":"eng","text":"Japanese (language)"}]}]}]}"#;
    assert_eq!(call(&app, "dictionary_lookup", json!({ "text": "日本語", "charIdx": 0 })).await.unwrap()["installed"], false);
    assert_eq!(call(&app, "load_dictionary", json!({ "json": dict, "version": "t" })).await.unwrap()["entries"], 1);
    let hit = call(&app, "dictionary_lookup", json!({ "text": "これは日本語", "char_idx": 3 })).await.unwrap();
    assert_eq!(hit["entry"]["expression"], "日本語", "camelCase and snake_case arguments are both accepted");
    // grammar analysis is a locked Supporter feature
    assert_eq!(call(&app, "sentence_analysis", json!({ "text": "日本語", "charIdx": 0 })).await.unwrap_err(), "supporter_feature:grammar_analysis");

    let card = json!({ "word": "日本語", "reading": "にほんご", "meaning": "Japanese", "sentence": "日本語を話す。", "timestamp_secs": 3.5, "series": "S", "jlpt": 3 });
    call(&app, "flashcard_add", json!({ "card": card })).await.unwrap();
    assert_eq!(call(&app, "stats_summary", json!({ "days": 7 })).await.unwrap()["totals"]["words_saved"], 1);
    let backup = call(&app, "backup_export", json!({ "format": "csv" })).await.unwrap();
    assert_eq!(backup["count"], 1);
    call(&app, "flashcard_delete", json!({ "id": 1 })).await.unwrap();
    let back = call(&app, "backup_import", json!({ "text": backup["content"] })).await.unwrap();
    assert_eq!(back, json!({ "added": 1, "skipped": 0 }));
    assert_eq!(call(&app, "flashcards_list", json!({})).await.unwrap()[0]["word"], "日本語");
    // the Anki-formatted export stays a Supporter feature
    assert_eq!(call(&app, "anki_export", json!({ "deck": "d" })).await.unwrap_err(), "supporter_feature:anki_export");
}

#[tokio::test]
async fn addons_install_and_query_through_invoke() {
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/manifest.json")).respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "id": "com.example.a", "version": "1.0.0", "name": "A", "types": ["anime"], "resources": ["stream"] }))).mount(&server).await;
    Mock::given(method("GET")).and(path_regex(r"^/stream/anime/anilist.*7\.json$")).respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "streams": [{ "name": "1080p", "url": "https://cdn.example/a.mp4" }, { "name": "hash", "infoHash": "0000000000000000000000000000000000000000" }] }))).mount(&server).await;
    let (app, _d) = app().await;
    assert_eq!(call(&app, "install_addon", json!({ "url": server.uri() })).await.unwrap()["id"], "com.example.a");
    let r = call(&app, "anime_streams", json!({ "anilistId": 7 })).await.unwrap();
    assert_eq!(r["queried"], 1);
    assert_eq!(r["outcome"]["views"].as_array().unwrap().iter().filter(|v| v["playable"] == false).count(), 1);
    call(&app, "addon_set_enabled", json!({ "id": "com.example.a", "enabled": false })).await.unwrap();
    assert_eq!(call(&app, "addons_list", json!({})).await.unwrap()[0]["enabled"], false);
    call(&app, "addon_remove", json!({ "id": "com.example.a" })).await.unwrap();
    assert!(call(&app, "addon_remove", json!({ "id": "com.example.a" })).await.is_err());
}

#[tokio::test]
async fn an_answer_larger_than_one_mebibyte_is_refused() {
    let (app, _d) = app().await;
    let big = "x".repeat(1_200_000);
    let card = json!({ "word": "w", "meaning": big });
    call(&app, "flashcard_add", json!({ "card": card })).await.unwrap();
    let err = call(&app, "flashcards_list", json!({})).await.unwrap_err();
    assert!(err.contains("too large"), "{err}");
}

#[test]
fn the_command_layer_has_no_tauri_sqlite_or_http_client_dependency() {
    let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../commands/Cargo.toml")).unwrap();
    let deps = toml.split("[dev-dependencies]").next().unwrap().to_lowercase();
    for forbidden in ["tauri", "rusqlite", "reqwest", "tokio", "walkdir"] {
        assert!(!deps.contains(forbidden), "immersion-commands must not depend on `{forbidden}`");
    }
}

// ---------- AniList -> addon identifiers, episodes ----------

fn regex_escape(s: &str) -> String {
    s.chars().flat_map(|c| if c.is_ascii_alphanumeric() || matches!(c, '/' | ':' | '-' | '_') { vec![c] } else { vec!['\\', c] }).collect()
}

async fn addon_server(id: &str, id_prefixes: Option<Vec<&str>>, stream_path: &str, name: &str, hash_digit: char) -> wiremock::MockServer {
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    // the client may or may not percent-encode the ':' of an identifier
    let stream_re = format!("^{}$", regex_escape(stream_path).replace(':', "(?::|%3[Aa])"));
    let mut manifest = json!({ "id": id, "version": "1.0.0", "name": id, "types": ["anime"], "resources": ["stream", "subtitles"] });
    if let Some(p) = id_prefixes {
        manifest["idPrefixes"] = json!(p);
    }
    Mock::given(method("GET")).and(path("/manifest.json")).respond_with(ResponseTemplate::new(200).set_body_json(manifest)).mount(&server).await;
    Mock::given(method("GET")).and(path_regex(stream_re))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "streams": [{ "name": name, "title": "Show - 03\n👤 42 💾 1.4 GB", "infoHash": hash_digit.to_string().repeat(40), "fileIdx": 0 }] })))
        .mount(&server).await;
    server
}

async fn mapping_server(kitsu: Option<&str>) -> wiremock::MockServer {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let data = match kitsu {
        Some(k) => json!([{ "id": "1", "type": "mappings", "relationships": { "item": { "data": { "type": "anime", "id": k } } } }]),
        None => json!([]),
    };
    Mock::given(method("GET")).and(path("/mappings"))
        .and(query_param("filter[externalSite]", "anilist/anime")).and(query_param("filter[externalId]", "7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": data }))).mount(&server).await;
    server
}

#[tokio::test]
async fn each_addon_is_asked_with_the_identifier_it_understands_for_the_chosen_episode() {
    let ids = mapping_server(Some("7442")).await;
    let kitsu_addon = addon_server("com.example.kitsu", Some(vec!["kitsu"]), "/stream/anime/kitsu:7442:3.json", "kitsu-source", '1').await;
    let anilist_addon = addon_server("com.example.anilist", Some(vec!["anilist"]), "/stream/anime/anilist:7:3.json", "anilist-source", '2').await;
    // no declared prefix: it handles both identifiers, and must be asked once, with the preferred one
    let any_addon = addon_server("com.example.any", None, "/stream/anime/kitsu:7442:3.json", "any-source", '3').await;

    let (app, _d) = app_with_id_map(&ids.uri()).await;
    for a in [&kitsu_addon, &anilist_addon, &any_addon] {
        call(&app, "install_addon", json!({ "url": a.uri() })).await.unwrap();
    }
    let r = call(&app, "anime_streams", json!({ "anilistId": 7, "episode": 3 })).await.unwrap();
    assert_eq!(r["ids"], json!(["kitsu:7442:3", "anilist:7:3"]));
    assert_eq!(r["id_mapping"], "ok");
    assert_eq!(r["queried"], 3);
    let names: Vec<String> = r["outcome"]["all"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names.len(), 3, "{names:?}");

    // each addon answered for its own identifier and none was asked twice
    for (server, expected) in [(&kitsu_addon, 1), (&anilist_addon, 1), (&any_addon, 1)] {
        let streams = server.received_requests().await.unwrap().iter().filter(|q| q.url.path().starts_with("/stream/")).count();
        assert_eq!(streams, expected, "{} was asked {streams} time(s)", server.uri());
    }
    assert!(any_addon.received_requests().await.unwrap().iter().any(|q| q.url.path().replace("%3A", ":").replace("%3a", ":") == "/stream/anime/kitsu:7442:3.json"));

    // seeders and size are read from the title for the UI
    let meta = &r["outcome"]["meta"][0];
    assert_eq!(meta["seeders"], 42);
    assert_eq!(meta["size"], 1_400_000_000u64);

    // the mapping is stored: the second request does not reach the mapping service again
    call(&app, "anime_streams", json!({ "anilistId": 7, "episode": 4 })).await.unwrap();
    assert_eq!(ids.received_requests().await.unwrap().len(), 1, "mapping looked up once, then served from the local store");
}

#[tokio::test]
async fn without_a_mapping_the_anilist_identifier_is_still_tried_and_the_ui_is_told() {
    let anilist_addon = addon_server("com.example.anilist", Some(vec!["anilist"]), "/stream/anime/anilist:7:1.json", "anilist-source", '2').await;
    let kitsu_addon = addon_server("com.example.kitsu", Some(vec!["kitsu"]), "/stream/anime/kitsu:7442:1.json", "kitsu-source", '1').await;

    // 1. the service has no counterpart for this title
    let none = mapping_server(None).await;
    let (app, _d) = app_with_id_map(&none.uri()).await;
    for a in [&anilist_addon, &kitsu_addon] {
        call(&app, "install_addon", json!({ "url": a.uri() })).await.unwrap();
    }
    let r = call(&app, "anime_streams", json!({ "anilistId": 7, "episode": 1 })).await.unwrap();
    assert_eq!((r["id_mapping"].as_str().unwrap(), r["ids"].clone()), ("unknown", json!(["anilist:7:1"])));
    assert_eq!(r["queried"], 1, "the Kitsu addon cannot be asked without a Kitsu id");
    assert_eq!(r["outcome"]["all"].as_array().unwrap().len(), 1);

    // 2. the service is down: the request still works, and says why the mapping is missing
    let (app2, _d2) = app_with_id_map(NO_ID_MAP).await;
    call(&app2, "install_addon", json!({ "url": anilist_addon.uri() })).await.unwrap();
    let r = call(&app2, "anime_streams", json!({ "anilistId": 7, "episode": 1 })).await.unwrap();
    assert!(r["id_mapping"].as_str().unwrap().starts_with("unavailable"), "{r}");
    assert_eq!(r["outcome"]["all"].as_array().unwrap().len(), 1);
    assert!(call(&app2, "anime_streams", json!({ "anilistId": -1 })).await.is_err(), "a bad id is an error, not a request");
}

#[tokio::test]
async fn a_film_is_asked_without_an_episode_number() {
    let ids = mapping_server(Some("7442")).await;
    let a = addon_server("com.example.kitsu", Some(vec!["kitsu"]), "/stream/anime/kitsu:7442.json", "film-source", '4').await;
    let (app, _d) = app_with_id_map(&ids.uri()).await;
    call(&app, "install_addon", json!({ "url": a.uri() })).await.unwrap();
    let r = call(&app, "anime_streams", json!({ "anilistId": 7 })).await.unwrap();
    assert_eq!(r["ids"], json!(["kitsu:7442", "anilist:7"]));
    assert_eq!(r["outcome"]["all"].as_array().unwrap().len(), 1);
}

// ---------- dictionary languages ----------

#[tokio::test]
async fn the_dictionary_is_shown_in_the_languages_the_user_chose_with_english_as_fallback() {
    let (app, _d) = app().await;
    let dict = r#"{"words":[{"id":1,"kanji":[{"common":true,"text":"学校"}],"kana":[{"text":"がっこう"}],"sense":[
        {"partOfSpeech":["n"],"gloss":[{"lang":"eng","text":"school"},{"lang":"fre","text":"école"},{"lang":"ger","text":"Schule"}]},
        {"partOfSpeech":["n"],"gloss":[{"lang":"eng","text":"educational institution"}]}]}]}"#;
    let info = call(&app, "load_dictionary", json!({ "json": dict, "version": "t" })).await.unwrap();
    assert_eq!(info["languages"], json!(["eng", "fre", "ger"]));

    async fn lookup(app: &immersion_native::AppState) -> Value {
        call(app, "dictionary_lookup", json!({ "text": "学校", "charIdx": 0 })).await.unwrap()["entry"].clone()
    }
    // nothing chosen: English
    let langs = call(&app, "dict_langs_get", json!({})).await.unwrap();
    assert_eq!((langs["selected"].clone(), langs["available"].clone()), (json!(["eng"]), json!(["eng", "fre", "ger"])));
    assert_eq!(lookup(&app).await["glosses"], json!(["school", "educational institution"]));

    // French first: the sense that has no French gloss falls back to English, and the UI is told which languages came
    call(&app, "dict_langs_set", json!({ "langs": ["fre", "eng"] })).await.unwrap();
    let e = lookup(&app).await;
    assert_eq!(e["glosses"], json!(["école", "educational institution"]));
    assert_eq!(e["langs"], json!(["fre", "eng"]));
    call(&app, "dict_langs_set", json!({ "langs": ["ger"] })).await.unwrap();
    assert_eq!(lookup(&app).await["glosses"], json!(["Schule", "educational institution"]));

    // bad input is refused and changes nothing
    assert!(call(&app, "dict_langs_set", json!({ "langs": ["français"] })).await.is_err());
    assert!(call(&app, "dict_langs_set", json!({ "langs": [] })).await.is_err());
    assert_eq!(call(&app, "dict_langs_get", json!({})).await.unwrap()["selected"], json!(["ger"]));
}

// ---------- sentence translation ----------

async fn translation_server(reply: Value) -> wiremock::MockServer {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/get")).respond_with(ResponseTemplate::new(200).set_body_json(reply)).mount(&server).await;
    server
}

#[tokio::test]
async fn nothing_is_sent_to_the_translation_service_until_the_user_has_accepted_it() {
    let server = translation_server(json!({ "responseData": { "translatedText": "Il fait beau." }, "responseStatus": 200 })).await;
    let (app, _d) = app_with(NO_ID_MAP, &server.uri()).await;
    let prefs = call(&app, "translate_prefs_get", json!({})).await.unwrap();
    assert_eq!((prefs["overlay"].clone(), prefs["machine"].clone(), prefs["auto"].clone(), prefs["target"].clone()), (json!(false), json!(false), json!(false), json!("fr")));

    let err = call(&app, "translate_sentence", json!({ "text": "今日はいい天気ですね。" })).await.unwrap_err();
    assert!(err.contains("machine translation is off"), "{err}");
    assert!(call(&app, "translate_prefs_set", json!({ "auto": true })).await.is_err(), "automatic translation needs the opt-in first");
    // showing the overlay is not consent
    call(&app, "translate_prefs_set", json!({ "overlay": true })).await.unwrap();
    assert!(call(&app, "translate_sentence", json!({ "text": "今日" })).await.is_err());
    assert_eq!(server.received_requests().await.unwrap().len(), 0, "not one request left the application");

    call(&app, "translate_prefs_set", json!({ "machine": true })).await.unwrap();
    let t = call(&app, "translate_sentence", json!({ "text": "今日はいい天気ですね。" })).await.unwrap();
    assert_eq!((t["text"].clone(), t["cached"].clone(), t["target"].clone()), (json!("Il fait beau."), json!(false), json!("fr")));
    let req = &server.received_requests().await.unwrap()[0];
    let q: std::collections::HashMap<_, _> = req.url.query_pairs().into_owned().collect();
    assert_eq!((q["q"].as_str(), q["langpair"].as_str()), ("今日はいい天気ですね。", "ja|fr"));
    assert_eq!(q.len(), 2, "nothing else is sent: {q:?}");

    // the same sentence is never sent twice
    assert_eq!(call(&app, "translate_sentence", json!({ "text": " 今日はいい天気ですね。 " })).await.unwrap()["cached"], true);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // withdrawing consent stops it again, and switches the automatic mode off
    call(&app, "translate_prefs_set", json!({ "auto": true })).await.unwrap();
    assert_eq!(call(&app, "translate_prefs_get", json!({})).await.unwrap()["auto"], true);
    let p = call(&app, "translate_prefs_set", json!({ "machine": false })).await.unwrap();
    assert_eq!((p["machine"].clone(), p["auto"].clone()), (json!(false), json!(false)));
    assert!(call(&app, "translate_sentence", json!({ "text": "別の文" })).await.is_err());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn translation_errors_are_plain_and_a_quota_message_is_never_shown_as_a_translation() {
    let server = translation_server(json!({ "responseData": { "translatedText": "MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS FOR TODAY." }, "responseStatus": 429 })).await;
    let (app, _d) = app_with(NO_ID_MAP, &server.uri()).await;
    call(&app, "translate_prefs_set", json!({ "machine": true, "target": "EN" })).await.unwrap();
    assert_eq!(call(&app, "translate_prefs_get", json!({})).await.unwrap()["target"], "en");
    let err = call(&app, "translate_sentence", json!({ "text": "今日" })).await.unwrap_err();
    assert!(err.contains("quota"), "{err}");
    assert!(!err.contains("MYMEMORY"));
    // a failure is not stored: the next try asks again
    call(&app, "translate_sentence", json!({ "text": "今日" })).await.unwrap_err();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);

    assert!(call(&app, "translate_prefs_set", json!({ "target": "ja" })).await.is_err(), "Japanese is the source, not a target");
    assert!(call(&app, "translate_prefs_set", json!({ "target": "francais" })).await.is_err());
    let long = "あ".repeat(200); // 600 bytes
    assert!(call(&app, "translate_sentence", json!({ "text": long })).await.unwrap_err().contains("trop longue"));
    assert!(call(&app, "translate_sentence", json!({ "text": "  " })).await.is_err());
    assert_eq!(server.received_requests().await.unwrap().len(), 2, "refused locally, nothing sent");

    // the service being down is a message, not a crash
    let (down, _d2) = app_with(NO_ID_MAP, NO_TRANSLATE).await;
    call(&down, "translate_prefs_set", json!({ "machine": true })).await.unwrap();
    assert!(call(&down, "translate_sentence", json!({ "text": "今日" })).await.unwrap_err().contains("injoignable"));
}

/// Against the real service (needs the network): `cargo test -p immersion-native --test commands -- --ignored live_translation`.
#[tokio::test]
#[ignore = "calls the real translation service"]
async fn live_translation_service_answers_in_the_shape_we_parse() {
    let (app, _d) = app_with(NO_ID_MAP, immersion_core::translate::DEFAULT_ENDPOINT).await;
    call(&app, "translate_prefs_set", json!({ "machine": true, "target": "en" })).await.unwrap();
    let r = call(&app, "translate_sentence", json!({ "text": "猫が好きです。" })).await;
    println!("LIVE: {r:?}");
    match r {
        Ok(t) => assert!(!t["text"].as_str().unwrap().is_empty() && t["text"].as_str().unwrap().to_lowercase().contains("cat"), "{t}"),
        Err(e) => assert!(e.contains("quota"), "an error other than the quota: {e}"),
    }
}
