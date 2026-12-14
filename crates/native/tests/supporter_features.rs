//! Every Supporter feature, each locked and unlocked, plus CA9 / CA10 at application level.

use addon_protocol::Stream;
use immersion_core::anki::{export_csv, import_anki_csv, ImportOptions};
use immersion_core::cloud::{CloudSettings, CloudSync, NoopCloudSync, SyncStatus};
use immersion_core::error::FeatureError;
use immersion_core::flags::{self, EnabledFor, Flag};
use immersion_core::flashcards::Flashcard;
use immersion_native::{boot, license_path, AppState};
use immersion_core::stats::date_of;
use immersion_core::stream_filters::{apply, source_view, Codec, SortKey, StreamFilter, UNSUPPORTED_P2P_LABEL};
use licensing::{issue, Feature, FeatureGate, KeyPair, LicensePayload, LicenseStatus, LicenseStore, Plan, CORE_FEATURES};

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;

fn kp() -> KeyPair {
    KeyPair::from_secret_bytes([7u8; 32])
}

async fn app_with(plan: Option<(Plan, Option<i64>)>) -> (AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let first = boot(dir.path(), kp().public_bytes(), NOW).await.unwrap();
    if let Some((plan, expires)) = plan {
        let id = immersion_core::store::install_id(&*first.db, "x").await.unwrap();
        let token = issue(&kp(), &LicensePayload { v: 1, license_id: "L".into(), plan, issued_at: NOW - 40 * DAY, expires_at: expires, machine_ids: vec![] });
        LicenseStore::new(license_path(dir.path()), &id).save(&token).unwrap();
    }
    drop(first);
    (boot(dir.path(), kp().public_bytes(), NOW).await.unwrap(), dir)
}

async fn free() -> (AppState, tempfile::TempDir) {
    app_with(None).await
}
async fn lifetime() -> (AppState, tempfile::TempDir) {
    app_with(Some((Plan::SupporterLifetime, None))).await
}
fn card(word: &str) -> Flashcard {
    Flashcard { id: 0, profile_id: 0, word: word.into(), reading: "よみ".into(), meaning: "to read, \"quoted\"".into(), sentence: "これは<b>文</b>, です。".into(), timestamp_secs: 754.0, series: "Serial Experiments Lain".into(), jlpt: Some(3), tags: vec![] }
}
fn locked_key(r: Result<impl std::fmt::Debug, FeatureError>) -> String {
    match r {
        Err(FeatureError::Locked(k)) => k.to_string(),
        other => panic!("expected Locked, got {other:?}"),
    }
}

// ---------- T6 profiles ----------
#[tokio::test]
async fn profiles_locked_then_unlocked_and_isolated() {
    let (free, _d) = free().await;
    let g = free.gate();
    assert_eq!(free.profiles.list().await.unwrap().len(), 1, "a default profile exists");
    assert_eq!(locked_key(free.profiles.create(&g, "Alice", Some(3)).await), "multiple_profiles");
    assert!(free.profiles.delete(1).await.is_err(), "default profile cannot be deleted");
    // basic features work in the default profile without a licence
    free.flashcards.add(free.active_profile().await, &card("読む")).await.unwrap();
    assert_eq!(free.flashcards.list(1).await.unwrap().len(), 1);

    let (app, _d2) = lifetime().await;
    let g = app.gate();
    let alice = app.profiles.create(&g, "Alice", Some(3)).await.unwrap();
    app.flashcards.add(1, &card("読む")).await.unwrap();
    app.flashcards.add(alice.id, &card("書く")).await.unwrap();
    app.flashcards.add(alice.id, &card("聞く")).await.unwrap();
    assert_eq!(app.flashcards.list(1).await.unwrap().len(), 1);
    assert_eq!(app.flashcards.list(alice.id).await.unwrap().len(), 2, "flashcards are isolated per profile");
    app.stats.record_word(alice.id, NOW).await.unwrap();
    assert_eq!(app.stats.totals(1).await.unwrap().words_saved, 0, "stats are isolated per profile");
    app.profiles.set_pref(alice.id, "theme", "dark").await.unwrap();
    assert_eq!(app.profiles.get_pref(1, "theme").await.unwrap(), None, "preferences are isolated per profile");
    app.profiles.set_active(&g, alice.id).await.unwrap();
    assert_eq!(app.active_profile().await, alice.id);
    // deleting a profile removes its data; the default one stays
    app.profiles.delete(alice.id).await.unwrap();
    assert_eq!(app.active_profile().await, 1);
    assert_eq!(app.flashcards.list(alice.id).await.unwrap().len(), 0);
}

#[tokio::test]
async fn the_library_is_scoped_by_profile() {
    let (app, _d) = lifetime().await;
    let alice = app.profiles.create(&app.gate(), "Alice", None).await.unwrap();
    app.db.put("library_items", "000000000001:/a.mkv", &serde_json::json!({ "path": "/a.mkv", "title_guess": "A", "scanned_at": 0 })).await.unwrap();
    assert_eq!(app.library.items(1).await.unwrap().len(), 1);
    assert_eq!(app.library.items(alice.id).await.unwrap().len(), 0);
}

#[tokio::test]
async fn a_lapsed_licence_falls_back_to_the_default_profile() {
    let (app, dir) = lifetime().await;
    let alice = app.profiles.create(&app.gate(), "Alice", None).await.unwrap();
    app.profiles.set_active(&app.gate(), alice.id).await.unwrap();
    assert_eq!(app.active_profile().await, alice.id);
    // same data directory, no licence any more
    let id = immersion_core::store::install_id(&*app.db, "x").await.unwrap();
    drop(app);
    LicenseStore::new(license_path(dir.path()), &id).save("garbage").ok();
    let again = boot(dir.path(), kp().public_bytes(), NOW).await.unwrap();
    assert!(!again.license_status().is_active());
    assert_eq!(again.active_profile().await, 1, "Alice's data is kept but unreachable");
    assert_eq!(again.profiles.list().await.unwrap().len(), 2);
}

// ---------- T7 stats ----------
#[tokio::test]
async fn stats_aggregate_ten_minutes_and_five_words() {
    let (app, _d) = lifetime().await;
    for i in 0..20 {
        app.stats.record_watch(1, NOW + i * 30, 30).await.unwrap(); // 20 × 30 s = 10 min
    }
    for _ in 0..5 {
        app.stats.record_word(1, NOW).await.unwrap();
    }
    app.stats.record_episode(1, NOW, "Lain", 1, Some(2)).await.unwrap();
    app.stats.record_episode(1, NOW, "Lain", 1, Some(2)).await.unwrap(); // same episode: not counted twice
    let s = app.stats.summary(&app.gate(), 1, NOW, 7).await.unwrap();
    assert!(!s.locked);
    assert_eq!(s.totals.seconds_watched, 600);
    assert_eq!(s.totals.words_saved, 5);
    assert_eq!(s.totals.episodes_watched, 1);
    assert_eq!(s.totals.series_started, 1);
    let d = s.detailed.unwrap();
    assert_eq!(d.days.len(), 7);
    assert_eq!(d.days.last().unwrap().seconds_watched, 600);
    assert_eq!(d.in_progress[0].series, "Lain");
    app.stats.record_episode(1, NOW, "Lain", 2, Some(2)).await.unwrap();
    let s = app.stats.summary(&app.gate(), 1, NOW, 30).await.unwrap();
    assert_eq!(s.totals.series_completed, 1);
    assert!(s.detailed.unwrap().in_progress.is_empty());
    assert!(app.stats.summary(&app.gate(), 1, NOW, 5).await.is_err());
}

#[tokio::test]
async fn stats_without_a_licence_show_raw_totals_only() {
    let (app, _d) = free().await;
    app.stats.record_watch(1, NOW, 120).await.unwrap();
    app.stats.record_word(1, NOW).await.unwrap();
    let s = app.stats.summary(&app.gate(), 1, NOW, 7).await.unwrap();
    assert!(s.locked && s.detailed.is_none());
    assert_eq!((s.totals.seconds_watched, s.totals.words_saved), (120, 1));
    assert_eq!(date_of(0), "1970-01-01");
    assert_eq!(date_of(NOW), "2027-01-15");
}

// ---------- T8 Anki ----------
#[tokio::test]
async fn anki_export_and_import_roundtrip() {
    let (app, _d) = lifetime().await;
    let cards = vec![card("読む"), card("書く"), Flashcard { series: String::new(), jlpt: None, ..card("聞く") }];
    let csv = export_csv(&app.gate(), &cards, "日本語 Deck").unwrap();
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines[0], "Front,Back,Tags,Deck");
    assert_eq!(lines.len(), 4);
    assert!(csv.contains("読む") && csv.contains("日本語 Deck"), "UTF-8 is preserved");
    assert!(csv.contains("<br>to read, \"\"quoted\"\"<br>"), "commas and quotes are escaped");
    assert!(csv.contains("immersion jlpt::N3 Serial_Experiments_Lain"));
    assert!(csv.contains("[12:34] Serial Experiments Lain"));
    assert!(csv.contains("&lt;b&gt;"), "HTML in a sentence is escaped");
    let back = import_anki_csv(&app.gate(), &csv, &[], &ImportOptions { has_header: true, ..Default::default() }).unwrap().cards;
    assert_eq!(back.len(), 3);
    assert_eq!(back[0].word, "読む");
    assert_eq!(back[0].meaning, "to read, \"quoted\"");
    assert_eq!(back[0].sentence, "これは<b>文</b>, です。");
    assert_eq!((back[0].timestamp_secs, back[0].jlpt), (754.0, Some(3)));
    assert_eq!(back[0].series, "Serial Experiments Lain");
    assert_eq!(back[2].jlpt, None);
    assert!(import_anki_csv(&app.gate(), "Front,Back,Tags,Deck\n,x,,\n", &[], &ImportOptions { has_header: true, ..Default::default() }).is_err());
}

#[tokio::test]
async fn anki_is_locked_without_a_licence() {
    let (app, _d) = free().await;
    assert_eq!(locked_key(export_csv(&app.gate(), &[card("読む")], "d")), "anki_export");
    assert_eq!(locked_key(import_anki_csv(&app.gate(), "Front,Back,Tags,Deck\n", &[], &ImportOptions::default())), "anki_export");
}

// ---------- T9 filters ----------
fn s(name: &str, url: Option<&str>, hash: Option<&str>, size: u64, published: i64, subs: &[&str]) -> Stream {
    Stream {
        name: Some(name.into()),
        url: url.map(Into::into),
        info_hash: hash.map(Into::into),
        size: Some(size),
        published: Some(published),
        sub_langs: subs.iter().map(|x| x.to_string()).collect(),
        addon_id: Some("com.example.mock".into()),
        ..Default::default()
    }
}
fn five() -> Vec<Stream> {
    vec![
        s("480p x264", Some("https://h/a.mp4"), None, 300, 5, &["jpn"]),
        s("720p H.264", Some("https://h/b.mp4"), None, 600, 4, &["eng"]),
        s("1080p HEVC", Some("https://h/c.mp4"), None, 1200, 3, &["ja", "eng"]),
        s("1080p AV1", Some("https://h/d.mp4"), None, 900, 2, &["jpn"]),
        s("2160p HEVC", None, Some("abcdef0123456789abcdef0123456789abcdef01"), 4000, 1, &[]),
    ]
}

#[tokio::test]
async fn filters_reduce_the_list_and_show_all_restores_it() {
    let (app, _d) = lifetime().await;
    let g = app.gate();
    let out = apply(&g, five(), &StreamFilter::default());
    assert_eq!(out.shown.len(), 5);
    assert_eq!(out.meta[0].resolution, Some(2160), "default sort: quality");
    let f = StreamFilter { min_resolution: Some(1080), direct_only: true, ..Default::default() };
    let out = apply(&g, five(), &f);
    assert_eq!(out.shown.len(), 2);
    assert_eq!(out.all.len(), 5, "non destructive: every source is still there");
    let f = StreamFilter { codec: Some(Codec::H265), ..Default::default() };
    assert_eq!(apply(&g, five(), &f).shown.len(), 2);
    let f = StreamFilter { sub_lang: Some("ja".into()), ..Default::default() };
    assert_eq!(apply(&g, five(), &f).shown.len(), 3, "jpn and ja are the same language");
    let f = StreamFilter { sort: SortKey::Size, ..Default::default() };
    assert_eq!(apply(&g, five(), &f).all[0].size, Some(4000));
    let f = StreamFilter { sort: SortKey::Date, ..Default::default() };
    assert_eq!(apply(&g, five(), &f).all[0].published, Some(5));
    // "show all" = ignore `shown`
    let all = apply(&g, five(), &StreamFilter { min_resolution: Some(2160), ..Default::default() });
    assert_eq!(all.shown.len(), 1);
    assert_eq!(all.all.len(), 5);
}

#[tokio::test]
async fn without_a_licence_only_the_default_quality_sort_applies() {
    let (app, _d) = free().await;
    let f = StreamFilter { min_resolution: Some(1080), sort: SortKey::Date, ..Default::default() };
    let out = apply(&app.gate(), five(), &f);
    assert!(out.locked);
    assert_eq!(out.shown.len(), 5, "filters are not applied");
    assert_eq!(out.meta[0].resolution, Some(2160), "sorted by quality");
    assert!(!apply(&app.gate(), five(), &StreamFilter::default()).locked);
}

// ---------- T4 infoHash ----------
#[tokio::test]
async fn info_hash_sources_are_listed_disabled_and_explained() {
    let (app, _d) = free().await; // not a Supporter matter: same for everyone
    let out = apply(&app.gate(), five(), &StreamFilter::default());
    assert_eq!(out.views.len(), 5, "never dropped");
    let p2p = out.views.iter().find(|v| !v.playable).expect("the P2P source is listed");
    assert_eq!(p2p.disabled_reason.as_deref(), Some(UNSUPPORTED_P2P_LABEL));
    assert!(p2p.engine, "a hash source is flagged so that the desktop host can open it with its local engine");
    assert!(out.views.iter().filter(|v| v.playable).all(|v| !v.engine));
    let bad_hash = Stream { info_hash: Some("not-a-hash".into()), ..Default::default() };
    let v = source_view(&bad_hash);
    assert!(!v.playable && !v.engine && v.disabled_reason.is_some(), "a malformed hash is never offered to the engine");
    assert!(out.views.iter().filter(|v| v.playable).all(|v| v.disabled_reason.is_none()));
    let nameless = source_view(&Stream::default());
    assert!(!nameless.playable && nameless.disabled_reason.is_some() && !nameless.label.is_empty());
}

// ---------- T10 cloud ----------
#[tokio::test]
async fn cloud_sync_is_an_interface_with_a_noop_default() {
    assert_eq!(NoopCloudSync.status(), SyncStatus::NotConfigured);
    assert_eq!(NoopCloudSync.push(), SyncStatus::NotConfigured);
    assert_eq!(NoopCloudSync.pull(), SyncStatus::NotConfigured);

    let (free_app, _d) = free().await;
    assert_eq!(free_app.cloud.status(&free_app.gate()), SyncStatus::NotConfigured);
    assert_eq!(locked_key(free_app.cloud.configure(&free_app.gate(), "https://sync.example", "t").await), "cloud_sync");
    assert_eq!(locked_key(free_app.cloud.push(&free_app.gate())), "cloud_sync");

    let (app, _d2) = lifetime().await;
    let g = app.gate();
    assert!(app.cloud.configure(&g, "ftp://x", "t").await.is_err());
    app.cloud.configure(&g, "https://sync.example/api", "tok").await.unwrap();
    let cfg = app.cloud.config().await.unwrap();
    assert_eq!(cfg.backend_url, "https://sync.example/api");
    assert!(cfg.has_token);
    assert_eq!(app.cloud.status(&g), SyncStatus::NotConfigured, "no backend exists yet");
    assert_eq!(app.cloud.push(&g).unwrap(), SyncStatus::NotConfigured);

    struct Fake;
    impl CloudSync for Fake {
        fn push(&self) -> SyncStatus { SyncStatus::Pending }
        fn pull(&self) -> SyncStatus { SyncStatus::Synced { last_sync_unix: 1 } }
        fn status(&self) -> SyncStatus { SyncStatus::Error("down".into()) }
    }
    let c = CloudSettings::with_backend(app.ctx.clone(), Box::new(Fake));
    assert_eq!(c.status(&g), SyncStatus::Error("down".into()));
    assert_eq!(c.pull(&g).unwrap(), SyncStatus::Synced { last_sync_unix: 1 });
}

// ---------- T11 flags ----------
#[tokio::test]
async fn supporter_only_flags_follow_the_licence_and_env_flags_follow_the_environment() {
    let no_env = |_: &str| None;
    let sup: &Flag = flags::find("experimental_compact_player").unwrap();
    assert_eq!(sup.enabled_for, EnabledFor::SupporterOnly);
    let (free_app, _d) = free().await;
    let (sup_app, _d2) = lifetime().await;
    assert!(!flags::is_enabled(sup, &free_app.gate(), &no_env), "hidden without a licence");
    assert!(flags::is_enabled(sup, &sup_app.gate(), &no_env));
    let snap = flags::snapshot(&sup_app.gate(), &no_env);
    let entry = snap.iter().find(|f| f["flag_name"] == "experimental_compact_player").unwrap();
    assert_eq!(entry["experimental"], true, "the UI shows the Expérimental badge");
    // a supporter-only flag whose default is off stays off
    let off = Flag { default: false, ..*sup };
    assert!(!flags::is_enabled(&off, &sup_app.gate(), &no_env));
    // dev flags: environment
    let dev = flags::find("dev_debug_panel").unwrap();
    assert!(!flags::is_enabled(dev, &sup_app.gate(), &no_env), "a licence does not enable a dev flag");
    let env_on = |k: &str| (k == "IMMERSION_FLAG_DEV_DEBUG_PANEL").then(|| "1".to_string());
    assert!(flags::is_enabled(dev, &free_app.gate(), &env_on));
    // progressive rollout
    let all = flags::find("progressive_new_poster_grid").unwrap();
    assert!(!flags::is_enabled(all, &sup_app.gate(), &no_env));
    assert!(flags::is_enabled(&Flag { default: true, ..*all }, &free_app.gate(), &no_env));
}

// ---------- CA9 / CA10 ----------
async fn tiny_dictionary() -> immersion_core::dictionary::Dictionary {
    let json = r#"{"words":[{"id":1,"kanji":[{"common":true,"text":"本"}],"kana":[{"text":"ほん"}],"sense":[{"partOfSpeech":["n"],"gloss":[{"lang":"eng","text":"book"}]}]}]}"#;
    let db = std::sync::Arc::new(immersion_platform::NativeStorageBackend::open_in_memory().unwrap());
    immersion_core::dict_install::import_jmdict(json.as_bytes(), &*db, "test", "CC BY-SA 4.0").await.unwrap();
    immersion_core::dictionary::Dictionary::open(db).await.unwrap().unwrap()
}

async fn exercise_all(app: &AppState) -> Vec<(Feature, bool)> {
    let g = app.gate();
    let dict = tiny_dictionary().await;
    let goal = immersion_core::goals::Goal { kind: immersion_core::goals::GoalKind::WordsSaved, period: immersion_core::goals::Period::Daily, target: 3 };
    let t = |f: Feature, unlocked: bool| (f, unlocked);
    vec![
        t(Feature::MultipleProfiles, app.profiles.create(&g, "X", None).await.is_ok()),
        t(Feature::ImmersionStats, app.stats.summary(&g, 1, NOW, 7).await.unwrap().detailed.is_some()),
        t(Feature::AnkiExport, export_csv(&g, &[card("a")], "d").is_ok()),
        t(Feature::AdvancedStreamFilters, !apply(&g, five(), &StreamFilter { min_resolution: Some(2160), ..Default::default() }).locked),
        t(Feature::CloudSync, app.cloud.configure(&g, "https://s.example", "t").await.is_ok()),
        t(Feature::EarlyAccess, flags::is_enabled(flags::find("experimental_compact_player").unwrap(), &g, &|_| None)),
        t(Feature::GrammarAnalysis, immersion_core::grammar::analyze(&g, &dict, "本を読みたい", 0).await.is_ok()),
        t(Feature::ImmersionGoals, app.goals.set(&g, 1, &goal).await.is_ok()),
    ]
}

async fn core_intact(g: &FeatureGate, app: &AppState) {
    for f in CORE_FEATURES {
        assert!(g.core_available(f), "{f}");
    }
    // basic flows keep working: flashcards, stats collection, library, addons
    app.flashcards.add(app.active_profile().await, &card("基本")).await.unwrap();
    app.stats.record_word(app.active_profile().await, NOW).await.unwrap();
    assert!(app.library.items(1).await.is_ok());
    assert!(app.addons.list().await.is_ok());
    assert_eq!(app.stats.totals(1).await.unwrap().words_saved, 1);
}

#[tokio::test]
async fn ca9_expired_monthly_licence_locks_every_supporter_feature_and_keeps_the_core() {
    let (app, _d) = app_with(Some((Plan::SupporterMonthly, Some(NOW - 4 * DAY)))).await;
    assert!(matches!(app.license_status(), LicenseStatus::Expired(_)));
    let r = exercise_all(&app).await;
    assert_eq!(r.len(), Feature::ALL.len());
    for (f, unlocked) in r {
        assert!(!unlocked, "{} must be locked", f.key());
        assert!(!app.gate().is_enabled(f));
    }
    core_intact(&app.gate(), &app).await;
}

#[tokio::test]
async fn within_the_three_day_grace_period_features_stay_on() {
    let (app, _d) = app_with(Some((Plan::SupporterMonthly, Some(NOW - 2 * DAY)))).await;
    assert!(exercise_all(&app).await.iter().all(|(_, u)| *u));
}

#[tokio::test]
async fn ca10_lifetime_licence_unlocks_every_supporter_feature() {
    let (app, _d) = lifetime().await;
    let r = exercise_all(&app).await;
    assert_eq!(r.len(), Feature::ALL.len());
    for (f, unlocked) in r {
        assert!(unlocked, "{} must be unlocked", f.key());
    }
    core_intact(&app.gate(), &app).await;
}

#[tokio::test]
async fn ca3_no_licence_every_feature_has_a_locked_state() {
    let (app, _d) = free().await;
    for (f, unlocked) in exercise_all(&app).await {
        assert!(!unlocked, "{}", f.key());
    }
    core_intact(&app.gate(), &app).await;
}
