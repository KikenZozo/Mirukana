//! T1: the command layer. Every existing command goes through `App::invoke(command, json) -> json`, unchanged in behaviour.

use immersion_native::boot;
use licensing::{issue, KeyPair, LicensePayload, Plan};
use serde_json::{json, Value};

const NOW: i64 = 1_800_000_000;

fn kp() -> KeyPair {
    KeyPair::from_secret_bytes([11u8; 32])
}

async fn app() -> (immersion_native::AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (boot(dir.path(), kp().public_bytes(), NOW).await.unwrap(), dir)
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
