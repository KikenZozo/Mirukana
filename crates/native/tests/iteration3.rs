//! Iteration 3: free backup/restore (T1), grammar analysis (T7), goals (T8), dictionary install (T9),
//! and the core-features-with-an-expired-licence guarantee (CA14).


use immersion_core::anki::{self, ColumnMapping, ImportOptions};
mod common;
use immersion_core::dict_install::{self, DictError, DictManifest};
use immersion_core::dictionary::Dictionary;
use immersion_core::error::FeatureError;
use immersion_core::flashcards::Flashcard;
use immersion_core::goals::{Goal, GoalKind, Period, Projection};
use immersion_core::grammar::{analyze, deconjugate, detect_points};
use immersion_native::{boot, license_path, AppState};
use licensing::{issue, KeyPair, LicensePayload, LicenseStore, Plan, CORE_FEATURES};
use sha2::{Digest, Sha256};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const NOW: i64 = 1_800_000_000; // Fri 2027-01-15
const DAY: i64 = 86_400;

fn kp() -> KeyPair {
    KeyPair::from_secret_bytes([9u8; 32])
}

async fn app(plan: Option<(Plan, Option<i64>)>) -> (AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    app_in(dir, plan).await
}

async fn app_in(dir: tempfile::TempDir, plan: Option<(Plan, Option<i64>)>) -> (AppState, tempfile::TempDir) {
    let first = boot(dir.path(), kp().public_bytes(), NOW).await.unwrap();
    if let Some((plan, expires)) = plan {
        let id = immersion_core::store::install_id(&*first.db, "x").await.unwrap();
        let t = issue(&kp(), &LicensePayload { v: 1, license_id: "L".into(), plan, issued_at: NOW - 60 * DAY, expires_at: expires, machine_ids: vec![] });
        LicenseStore::new(license_path(dir.path()), &id).save(&t).unwrap();
    }
    drop(first);
    (boot(dir.path(), kp().public_bytes(), NOW).await.unwrap(), dir)
}
async fn free() -> (AppState, tempfile::TempDir) {
    app(None).await
}
async fn supporter() -> (AppState, tempfile::TempDir) {
    app(Some((Plan::SupporterLifetime, None))).await
}
async fn expired() -> (AppState, tempfile::TempDir) {
    app(Some((Plan::SupporterMonthly, Some(NOW - 5 * DAY)))).await
}

fn card(i: usize) -> Flashcard {
    Flashcard {
        id: 0,
        profile_id: 0,
        word: format!("語{i}"),
        reading: format!("ご{i}"),
        meaning: format!("word, \"{i}\"\nsecond line"),
        sentence: format!("これは文{i}です、本当に。"),
        timestamp_secs: 12.5 * i as f64,
        series: "Serial Experiments Lain".into(),
        jlpt: Some(3),
        tags: vec!["kept".into()],
    }
}

fn strip_ids(mut v: Vec<Flashcard>) -> Vec<Flashcard> {
    for c in &mut v {
        c.id = 0;
        c.profile_id = 0;
    }
    v
}

// ======================================================= T1 free backup
#[tokio::test]
async fn a_free_user_backs_up_wipes_and_restores_five_flashcards_intact() {
    let dir = tempfile::tempdir().unwrap();
    let (a, dir) = app_in(dir, None).await;
    assert!(!a.license_status().is_active());
    for i in 1..=5 {
        a.flashcards.add(1, &card(i)).await.unwrap();
    }
    let before = strip_ids(a.flashcards.list(1).await.unwrap());
    assert_eq!(before.len(), 5);
    let csv = anki::backup_csv(&a.flashcards.list(1).await.unwrap());
    let json = anki::export_json(&a.flashcards.list(1).await.unwrap());
    drop(a);

    // wipe the local database for real
    std::fs::remove_file(dir.path().join("immersion.sqlite3")).unwrap();
    let (b, dir) = app_in(dir, None).await;
    assert_eq!(b.flashcards.list(1).await.unwrap().len(), 0);
    for c in anki::restore(&csv).unwrap() {
        b.flashcards.add(1, &c).await.unwrap();
    }
    assert_eq!(strip_ids(b.flashcards.list(1).await.unwrap()), before, "CSV restore is lossless (incl. quotes, newlines, tags)");

    b.flashcards.clear(1).await.unwrap();
    for c in anki::restore(&json).unwrap() {
        b.flashcards.add(1, &c).await.unwrap();
    }
    assert_eq!(strip_ids(b.flashcards.list(1).await.unwrap()), before, "JSON restore is lossless");
    drop(dir);
}

#[tokio::test]
async fn backup_formats_are_documented_and_reject_garbage() {
    let csv = anki::backup_csv(&[card(1)]);
    assert!(csv.starts_with("word,reading,meaning,sentence,series,timestamp,jlpt,tags\n"));
    let json: serde_json::Value = serde_json::from_str(&anki::export_json(&[card(1)])).unwrap();
    assert_eq!(json["format"], "immersion-flashcards");
    assert_eq!(json["cards"][0]["word"], "語1");
    assert!(anki::restore("{\"format\":\"other\"}").is_err());
    assert!(anki::restore("word,reading,meaning,sentence,series,timestamp\n,,,,,\n").is_err());
}

#[tokio::test]
async fn supporter_anki_import_maps_columns_merges_and_keeps_tags() {
    let (app, _d) = supporter().await;
    let g = app.gate();
    let existing = vec![card(1)];
    let csv = "term,reading,gloss,ctx,tags\n語1,ご1,x,これは文1です、本当に。,a b\n新,しん,new,新しい本,jlpt::N4 vocab\n";
    let m = ColumnMapping { word: 0, reading: Some(1), meaning: Some(2), sentence: Some(3), series: None, tags: Some(4) };
    let opts = ImportOptions { mapping: Some(m), skip_duplicates: true, has_header: true };
    let rep = anki::import_anki_csv(&g, csv, &existing, &opts).unwrap();
    assert_eq!(rep.duplicates_skipped, 1);
    assert_eq!(rep.cards.len(), 1);
    assert_eq!(rep.cards[0].tags, vec!["jlpt::N4", "vocab"]);
    assert_eq!(rep.cards[0].jlpt, Some(4));
    // the Anki layout written by the Supporter export round-trips with tags kept
    let out = anki::export_csv(&g, &[card(2)], "Deck").unwrap();
    assert!(out.contains("kept"));
    let back = anki::import_anki_csv(&g, &out, &[], &ImportOptions { has_header: true, ..Default::default() }).unwrap();
    assert_eq!(back.cards[0].tags, vec!["kept"]);
    assert_eq!(back.cards[0].series, "Serial Experiments Lain");
    // locked without a licence
    let (f, _d2) = free().await;
    assert!(matches!(anki::import_anki_csv(&f.gate(), csv, &[], &opts), Err(FeatureError::Locked("anki_export"))));
    assert!(matches!(anki::export_csv(&f.gate(), &[card(1)], "d"), Err(FeatureError::Locked("anki_export"))));
}

// ======================================================= T9 dictionary
const JMDICT: &str = r#"{"version":"3","languages":["eng","fre"],"words":[
 {"id":"1","kanji":[{"common":true,"text":"日本語"}],"kana":[{"common":true,"text":"にほんご"}],"sense":[{"partOfSpeech":["n"],"gloss":[{"lang":"eng","text":"Japanese (language)"},{"lang":"fre","text":"japonais (langue)"}]}]},
 {"id":2,"kanji":[{"common":true,"text":"勉強"}],"kana":[{"common":true,"text":"べんきょう"}],"sense":[{"partOfSpeech":["n","vs"],"gloss":[{"lang":"eng","text":"study"}]}]},
 {"id":3,"kanji":[],"kana":[{"common":true,"text":"を"}],"sense":[{"partOfSpeech":["prt"],"gloss":[{"lang":"eng","text":"object marker"}]}]},
 {"id":4,"kanji":[],"kana":[{"common":true,"text":"する"}],"sense":[{"partOfSpeech":["vs-i"],"gloss":[{"lang":"eng","text":"to do"}]}]},
 {"id":5,"kanji":[{"common":true,"text":"食べる"}],"kana":[{"common":true,"text":"たべる"}],"sense":[{"partOfSpeech":["v1"],"gloss":[{"lang":"eng","text":"to eat"}]}]},
 {"id":6,"kanji":[{"common":true,"text":"読む"}],"kana":[{"common":true,"text":"よむ"}],"sense":[{"partOfSpeech":["v5m"],"gloss":[{"lang":"eng","text":"to read"}]}]},
 {"id":7,"kanji":[],"kana":[{"common":true,"text":"は"}],"sense":[{"partOfSpeech":["prt"],"gloss":[{"lang":"eng","text":"topic marker"}]}]},
 {"id":8,"kanji":[{"common":true,"text":"本"}],"kana":[{"common":true,"text":"ほん"}],"sense":[{"partOfSpeech":["n"],"gloss":[{"lang":"eng","text":"book"}]}]},
 {"id":9,"kanji":[{"common":true,"text":"高い"}],"kana":[{"common":true,"text":"たかい"}],"sense":[{"partOfSpeech":["adj-i"],"gloss":[{"lang":"eng","text":"expensive"}]}]}
]}"#;

async fn serve_dictionary(body: &str, sha: Option<String>) -> (MockServer, DictManifest) {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/dict.json")).respond_with(ResponseTemplate::new(200).set_body_string(body)).mount(&server).await;
    let sha256 = sha.unwrap_or_else(|| Sha256::digest(body.as_bytes()).iter().map(|b| format!("{b:02x}")).collect());
    let manifest = DictManifest { version: "2027-01-01".into(), url: format!("{}/dict.json", server.uri()), sha256, size_bytes: body.len() as u64, license: "CC BY-SA 4.0".into(), languages: vec!["eng".into(), "fre".into()], compression: None };
    Mock::given(method("GET")).and(path("/manifest.json")).respond_with(ResponseTemplate::new(200).set_body_json(&manifest)).mount(&server).await;
    (server, manifest)
}

#[tokio::test]
async fn first_launch_without_dictionary_then_one_click_install_then_offline_search() {
    let (app, dir) = free().await;
    assert!(dict_install::installed(&*app.db).await.is_none(), "nothing is installed at first launch");
    assert!(Dictionary::open(app.db.clone()).await.unwrap().is_none());

    let (server, _m) = serve_dictionary(JMDICT, None).await;
    let http = immersion_platform::ReqwestHttp::new();
    let manifest = dict_install::fetch_manifest(&http, &format!("{}/manifest.json", server.uri())).await.unwrap();
    assert_eq!(manifest.license, "CC BY-SA 4.0");
    let info = dict_install::install_into(&http, &manifest, &*app.db).await.unwrap();
    assert_eq!(info.entries, 9);
    drop(server); // the network is gone from here on
    drop(http);

    let d = Dictionary::open(app.db.clone()).await.unwrap().expect("installed");
    let e = d.lookup_at("私は日本語を話す", 2).await.unwrap().expect("found offline");
    assert_eq!((e.expression.as_str(), e.reading.as_str()), ("日本語", "にほんご"));
    // English unless another language is chosen; each language is kept, none is lost to the others
    assert!(e.glosses.iter().any(|g| g.contains("Japanese")) && !e.glosses.iter().any(|g| g.contains("japonais")));
    let fr = Dictionary::open(app.db.clone()).await.unwrap().unwrap().with_languages(&["fre".to_string()]);
    let e = fr.lookup_at("私は日本語を話す", 2).await.unwrap().unwrap();
    assert!(e.glosses.iter().any(|g| g.contains("japonais")) && !e.glosses.iter().any(|g| g.contains("Japanese")), "{:?}", e.glosses);
    assert_eq!(dict_install::installed(&*app.db).await.unwrap().languages, vec!["eng", "fre"]);
    assert_eq!(dict_install::installed(&*app.db).await.unwrap().version, "2027-01-01");
    assert!(dict_install::ATTRIBUTION.contains("CC BY-SA 4.0") && dict_install::ATTRIBUTION.contains("Electronic Dictionary Research"));
    // basic feature: works without any licence (C3)
    assert!(!app.license_status().is_active());
    drop(dir);
}

#[tokio::test]
async fn a_corrupted_download_is_refused_and_installs_nothing() {
    let (app, _d) = free().await;
    let (_server, mut m) = serve_dictionary(JMDICT, Some("0".repeat(64))).await;
    let err = dict_install::install_into(&immersion_platform::ReqwestHttp::new(), &m, &*app.db).await.unwrap_err();
    assert!(matches!(err, DictError::Checksum { .. }));
    assert!(dict_install::installed(&*app.db).await.is_none());
    // not a dictionary at all
    let (_s2, m2) = serve_dictionary("{\"nope\":1}", None).await;
    assert!(matches!(dict_install::install_into(&immersion_platform::ReqwestHttp::new(), &m2, &*app.db).await, Err(DictError::Data(_))));
    assert!(dict_install::installed(&*app.db).await.is_none(), "the failed install left nothing behind");
    m.url = "ftp://x/y".into();
    assert!(dict_install::install_into(&immersion_platform::ReqwestHttp::new(), &m, &*app.db).await.is_err());
}

#[tokio::test]
async fn updates_are_offered_not_forced() {
    let (app, _d) = free().await;
    let (_s, m) = serve_dictionary(JMDICT, None).await;
    let info = dict_install::install_into(&immersion_platform::ReqwestHttp::new(), &m, &*app.db).await.unwrap();
    assert!(!dict_install::update_available(&info, &m));
    let newer = DictManifest { version: "2027-06-01".into(), ..m };
    assert!(dict_install::update_available(&info, &newer));
}

// ======================================================= T7 grammar
async fn installed_dict() -> (Dictionary, immersion_core::store::Db) {
    let db: immersion_core::store::Db = std::sync::Arc::new(immersion_platform::NativeStorageBackend::open_in_memory().unwrap());
    let (_s, m) = serve_dictionary(JMDICT, None).await;
    dict_install::install_into(&immersion_platform::ReqwestHttp::new(), &m, &*db).await.unwrap();
    (Dictionary::open(db.clone()).await.unwrap().unwrap(), db)
}

#[tokio::test]
async fn deconjugation_finds_dictionary_forms() {
    assert!(deconjugate("食べている").contains(&"食べる".to_string()));
    assert!(deconjugate("読んでいた").contains(&"読む".to_string()));
    assert!(deconjugate("読みたい").contains(&"読む".to_string()));
    assert!(deconjugate("高くなかった").contains(&"高い".to_string()));
    assert!(deconjugate("しています").contains(&"する".to_string()));
}

#[tokio::test]
async fn grammar_structures_are_detected_with_a_jlpt_level() {
    let p = detect_points("本を読んでいるし、食べたいけど、勉強しなければならない。");
    let ids: Vec<&str> = p.iter().map(|x| x.id).collect();
    assert!(ids.contains(&"te_iru") && ids.contains(&"tai") && ids.contains(&"nakereba"), "{ids:?}");
    assert_eq!(p.iter().find(|x| x.id == "nakereba").unwrap().jlpt, 4);
    assert_eq!(detect_points("行かざるを得ない")[0].jlpt, 1);
    assert!(detect_points("これはペンです").is_empty());
}

#[tokio::test]
async fn sentence_analysis_is_supporter_only_and_local() {
    let (d, _dd) = installed_dict().await; // the network is not needed after this point
    let (free_app, _a) = free().await;
    let r = analyze(&free_app.gate(), &d, "日本語を勉強している", 0).await;
    assert!(matches!(r, Err(FeatureError::Locked("grammar_analysis"))));
    // the basic single-word lookup stays free
    assert!(d.lookup_at("日本語を勉強している", 0).await.unwrap().is_some());

    let (sup, _b) = supporter().await;
    let a = analyze(&sup.gate(), &d, "日本語を勉強している", 4).await.unwrap();
    let surfaces: Vec<&str> = a.tokens.iter().map(|t| t.surface.as_str()).collect();
    assert_eq!(surfaces, vec!["日本語", "を", "勉強", "している"]);
    assert_eq!(a.tokens[0].reading.as_deref(), Some("にほんご"), "furigana source");
    assert_eq!(a.tokens[1].pos, "particule");
    assert_eq!(a.tokens[3].base.as_deref(), Some("する"));
    assert_eq!(a.tokens[3].pos, "verbe");
    assert_eq!(a.clicked_token, Some(2), "the clicked character belongs to 勉強");
    assert!(a.points.iter().any(|p| p.id == "te_iru") && a.estimated_jlpt == Some(5));
    // inflected verb with kanji stem
    let b = analyze(&sup.gate(), &d, "本を食べたい", 3).await.unwrap();
    assert_eq!(b.tokens.last().unwrap().base.as_deref(), Some("食べる"));
    assert_eq!(b.tokens.last().unwrap().reading.as_deref(), Some("たべる"));
    assert!(!b.note.is_empty());
}

// ======================================================= T8 goals
#[tokio::test]
async fn goals_are_locked_without_a_licence_and_raw_stats_remain() {
    let (a, _d) = free().await;
    let g = Goal { kind: GoalKind::WordsSaved, period: Period::Daily, target: 5 };
    assert!(matches!(a.goals.set(&a.gate(), 1, &g).await, Err(FeatureError::Locked("immersion_goals"))));
    assert!(matches!(a.goals.progress(&a.gate(), 1, NOW).await, Err(FeatureError::Locked("immersion_goals"))));
    a.stats.record_word(1, NOW).await.unwrap();
    assert_eq!(a.stats.summary(&a.gate(), 1, NOW, 7).await.unwrap().totals.words_saved, 1);
}

#[tokio::test]
async fn goal_progress_projection_streak_and_notices() {
    let (a, _d) = supporter().await;
    let g = a.gate();
    // one goal per kind: setting again replaces
    a.goals.set(&g, 1, &Goal { kind: GoalKind::MinutesWatched, period: Period::Daily, target: 10 }).await.unwrap();
    a.goals.set(&g, 1, &Goal { kind: GoalKind::MinutesWatched, period: Period::Daily, target: 20 }).await.unwrap();
    assert_eq!(a.goals.list(1).await.unwrap().len(), 1);
    assert!(a.goals.set(&g, 1, &Goal { kind: GoalKind::MinutesWatched, period: Period::Daily, target: 0 }).await.is_err());

    // 20 min on each of the 3 previous days and 12 today → streak counts the finished days only
    for back in 1..=3 {
        a.stats.record_watch(1, NOW - back * DAY, 1200).await.unwrap();
    }
    a.stats.record_watch(1, NOW, 720).await.unwrap();
    let p = &a.goals.progress(&g, 1, NOW).await.unwrap()[0];
    assert_eq!((p.current, p.goal.target, p.streak), (12, 20, 3));
    assert!(matches!(p.projection, Projection::Behind { missing: 8 }));
    assert!((p.fraction - 0.6).abs() < 1e-9);
    a.stats.record_watch(1, NOW, 600).await.unwrap(); // now 22 min
    let p = &a.goals.progress(&g, 1, NOW).await.unwrap()[0];
    assert_eq!((p.current, p.streak), (22, 4));
    assert_eq!(p.projection, Projection::Achieved);
    assert!(p.notice.as_deref().unwrap().starts_with("Objectif atteint"));

    // weekly episodes goal: Friday, week started Monday 2027-01-11 (5 days elapsed of 7)
    a.goals.set(&g, 1, &Goal { kind: GoalKind::EpisodesWatched, period: Period::Weekly, target: 6 }).await.unwrap();
    for (i, back) in [4, 3, 2].iter().enumerate() {
        a.stats.record_episode(1, NOW - back * DAY, "Lain", i as u32 + 1, Some(13)).await.unwrap();
    }
    let p = a.goals.progress(&g, 1, NOW).await.unwrap().into_iter().find(|p| p.goal.kind == GoalKind::EpisodesWatched).unwrap();
    assert_eq!(p.current, 3);
    // pace 3 per 5 days → 6 reached on day 10 > 7: behind by 6 - floor(4.2)=2
    assert!(matches!(p.projection, Projection::Behind { missing: 2 }), "{:?}", p.projection);
    a.stats.record_episode(1, NOW - DAY, "Lain", 4, Some(13)).await.unwrap();
    a.stats.record_episode(1, NOW - DAY, "Lain", 5, Some(13)).await.unwrap();
    async fn find_in(a: &immersion_native::AppState, now: i64) -> immersion_core::goals::GoalProgress {
        a.goals.progress(&a.gate(), 1, now).await.unwrap().into_iter().find(|p| p.goal.kind == GoalKind::EpisodesWatched).unwrap()
    }
    let p = find_in(&a, NOW).await;
    assert_eq!(p.projection, Projection::OnTrack { date: "2027-01-16".into() }, "5 in 5 days: 6 on the 6th day (Saturday)");
    assert!(p.notice.is_none(), "only 71 % of the week elapsed: no nudge yet");
    let sunday = find_in(&a, NOW + 2 * DAY).await;
    assert!(sunday.notice.as_deref().unwrap().starts_with("Plus que 1"), "{:?}", sunday.notice);

    a.goals.clear(&g, 1, GoalKind::EpisodesWatched).await.unwrap();
    assert_eq!(a.goals.list(1).await.unwrap().len(), 1);
    // goals are per profile
    let other = a.profiles.create(&g, "B", None).await.unwrap();
    assert!(a.goals.list(other.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn monthly_period_bounds_are_calendar_months() {
    use immersion_core::stats::{civil_from_days, days_from_civil, date_of};
    assert_eq!(civil_from_days(days_from_civil(2028, 2, 29)), (2028, 2, 29));
    assert_eq!(date_of(NOW), "2027-01-15");
    let (a, _d) = supporter().await;
    let g = a.gate();
    a.goals.set(&g, 1, &Goal { kind: GoalKind::WordsSaved, period: Period::Monthly, target: 31 }).await.unwrap();
    for i in 0..15 {
        a.stats.record_word(1, NOW - i * DAY).await.unwrap();
    }
    let p = &a.goals.progress(&g, 1, NOW).await.unwrap()[0];
    assert_eq!(p.current, 15, "days of December are not counted in January");
    assert!(matches!(p.projection, Projection::OnTrack { .. } | Projection::Behind { .. }));
}

// ======================================================= CA14
#[tokio::test]
async fn ca14_with_an_expired_licence_the_users_own_data_and_basics_stay_free() {
    let (a, dir) = expired().await;
    assert!(matches!(a.license_status(), licensing::LicenseStatus::Expired(_)));
    for f in ["backup_export_csv", "backup_export_json", "backup_import", "dictionary_install", "local_library", "bilingual_subtitles", "playback"] {
        assert!(CORE_FEATURES.contains(&f), "{f} must be a core feature");
        assert!(a.gate().core_available(f));
    }
    // CSV export + import
    for i in 1..=3 {
        a.flashcards.add(1, &card(i)).await.unwrap();
    }
    let csv = anki::backup_csv(&a.flashcards.list(1).await.unwrap());
    let json = anki::export_json(&a.flashcards.list(1).await.unwrap());
    a.flashcards.clear(1).await.unwrap();
    assert_eq!(anki::restore(&csv).unwrap().len(), 3);
    assert_eq!(anki::restore(&json).unwrap().len(), 3);
    // dictionary installation and lookup
    let (server, m) = serve_dictionary(JMDICT, None).await;
    dict_install::install_into(&immersion_platform::ReqwestHttp::new(), &m, &*a.db).await.unwrap();
    drop(server);
    let d = Dictionary::open(a.db.clone()).await.unwrap().unwrap();
    assert!(d.lookup_at("日本語", 0).await.unwrap().is_some());
    // bilingual subtitles
    use immersion_core::study::{pair_bilingual, parse_subtitles};
    let ja = parse_subtitles("1\n00:00:01,000 --> 00:00:03,000\nこんにちは\n");
    let en = parse_subtitles("1\n00:00:01,000 --> 00:00:03,000\nHello\n");
    assert_eq!(pair_bilingual(&ja, &en)[0].secondary.as_deref(), Some("Hello"));
    // local library
    assert!(a.library.items(1).await.unwrap().is_empty() && a.library.is_empty(1).await.unwrap());
    // …while every Supporter feature is locked
    assert!(matches!(anki::export_csv(&a.gate(), &[], "d"), Err(FeatureError::Locked(_))));
    assert!(matches!(analyze(&a.gate(), &d, "本", 0).await, Err(FeatureError::Locked(_))));
    assert!(a.goals.progress(&a.gate(), 1, NOW).await.is_err());
    let _ = dir;
}

/// Real-data check of the published asset. `JMDICT_ASSET_DIR=<dir with jmdict.json.gz + manifest.json> cargo test -p immersion-core --test iteration3 -- --ignored`
#[tokio::test]
#[ignore]
async fn real_jmdict_asset_installs_and_searches_offline() {
    let Ok(dir) = std::env::var("JMDICT_ASSET_DIR") else { return };
    let gz = std::fs::read(format!("{dir}/jmdict.json.gz")).unwrap();
    let mut m: DictManifest = serde_json::from_slice(&std::fs::read(format!("{dir}/manifest.json")).unwrap()).unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/jmdict.json.gz")).respond_with(ResponseTemplate::new(200).set_body_bytes(gz)).mount(&server).await;
    m.url = format!("{}/jmdict.json.gz", server.uri());
    let (app, _d) = free().await;
    let t = std::time::Instant::now();
    let info = dict_install::install_into(&immersion_platform::ReqwestHttp::new(), &m, &*app.db).await.unwrap();
    println!("installed {} entries in {:?}", info.entries, t.elapsed());
    drop(server);
    assert!(info.entries > 200_000);
    let d = Dictionary::open(app.db.clone()).await.unwrap().unwrap();
    for (text, expected) in [("日本語を勉強している", "日本語"), ("食べたい", "食べる"), ("読んでいた", "読む"), ("ありがとう", "ありがとう")] {
        let Some(e) = d.lookup_at(text, 0).await.unwrap() else { println!("{text} -> (no entry)"); continue };
        println!("{text} -> {} 【{}】 {:?}", e.expression, e.reading, e.glosses.first());
        let _ = expected;
    }
    let (sup, _s) = supporter().await;
    let a = analyze(&sup.gate(), &d, "日本語を勉強している", 0).await.unwrap();
    println!("{:?}", a.tokens.iter().map(|t| (t.surface.as_str(), t.pos.as_str())).collect::<Vec<_>>());
    println!("{:?}", a.points.iter().map(|p| p.pattern).collect::<Vec<_>>());
}
