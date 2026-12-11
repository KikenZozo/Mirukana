//! The dictionary engine on a small but realistic JMdict: compound words are found from any of their characters,
//! inflected words come back with their dictionary form and the chain of inflections, several entries share a word,
//! the pitch accent travels with the reading. Nothing here touches the network.

use std::sync::Arc;

use immersion_core::dict_install::import_jmdict;
use immersion_core::dictionary::Dictionary;
use immersion_platform::{NativeStorageBackend, StorageBackend};
use serde_json::{json, Value};

fn w(id: u32, kanji: &[(&str, bool)], kana: &[(&str, bool, &[u8])], pos: &[&str], misc: &[&str], gloss: &[&str]) -> Value {
    json!({
        "id": id.to_string(),
        "kanji": kanji.iter().map(|(t, c)| json!({"common": c, "text": t, "tags": []})).collect::<Vec<_>>(),
        "kana": kana.iter().map(|(t, c, p)| json!({"common": c, "text": t, "tags": [], "appliesToKanji": ["*"], "pitch": p})).collect::<Vec<_>>(),
        "sense": [{"partOfSpeech": pos, "misc": misc, "gloss": gloss.iter().map(|g| json!({"lang": "eng", "text": g})).collect::<Vec<_>>()}],
    })
}

fn words() -> Vec<Value> {
    vec![
        w(1, &[("新幹線", true)], &[("しんかんせん", true, &[0])], &["n"], &[], &["Shinkansen", "bullet train"]),
        w(2, &[("新", false)], &[("しん", false, &[1])], &["pref"], &[], &["new"]),
        w(3, &[("幹線", true)], &[("かんせん", true, &[0])], &["n"], &[], &["trunk line"]),
        w(4, &[("幹", true)], &[("みき", true, &[1])], &["n"], &[], &["(tree) trunk"]),
        w(5, &[("食べる", true)], &[("たべる", true, &[2])], &["v1", "vt"], &[], &["to eat"]),
        w(6, &[("飲む", true)], &[("のむ", true, &[1])], &["v5m", "vt"], &[], &["to drink"]),
        w(7, &[("行く", true)], &[("いく", true, &[0]), ("ゆく", false, &[0])], &["v5k-s", "vi"], &[], &["to go"]),
        w(8, &[], &[("する", true, &[0])], &["vs-i"], &["uk"], &["to do"]),
        w(9, &[("来る", true)], &[("くる", true, &[1])], &["vk", "vi"], &[], &["to come"]),
        w(10, &[("高い", true)], &[("たかい", true, &[2])], &["adj-i"], &[], &["high", "expensive"]),
        w(11, &[], &[("ない", true, &[1])], &["adj-i"], &[], &["there is not"]),
        w(12, &[("学校", true)], &[("がっこう", true, &[0])], &["n"], &[], &["school"]),
        w(13, &[("日本語", true)], &[("にほんご", true, &[0])], &["n"], &[], &["Japanese (language)"]),
        w(14, &[("勉強", true)], &[("べんきょう", true, &[0])], &["n", "vs"], &[], &["study"]),
        w(15, &[("今日", true)], &[("きょう", true, &[1]), ("こんにち", false, &[0])], &["n-adv", "n-t"], &[], &["today"]),
        w(16, &[], &[("は", true, &[])], &["prt"], &[], &["topic marker"]),
        w(17, &[], &[("に", true, &[])], &["prt"], &[], &["locative particle"]),
        w(18, &[], &[("を", true, &[])], &["prt"], &[], &["object marker"]),
        w(19, &[("見る", true)], &[("みる", true, &[1])], &["v1", "vt"], &[], &["to see"]),
        w(20, &[("橋", true)], &[("はし", true, &[2])], &["n"], &[], &["bridge"]),
        w(21, &[("箸", true)], &[("はし", true, &[1])], &["n"], &[], &["chopsticks"]),
        w(22, &[("端", false)], &[("はし", false, &[0])], &["n"], &[], &["edge"]),
        w(23, &[("有難う", false)], &[("ありがとう", true, &[3])], &["int"], &["uk"], &["thank you"]),
        w(24, &[("彼", true)], &[("かれ", true, &[1])], &["pn"], &[], &["he"]),
        w(25, &[("話す", true)], &[("はなす", true, &[2])], &["v5s", "vt"], &[], &["to speak"]),
        w(26, &[("読む", true)], &[("よむ", true, &[1])], &["v5m", "vt"], &[], &["to read"]),
        w(27, &[("書く", true)], &[("かく", true, &[1])], &["v5k", "vt"], &[], &["to write"]),
        w(28, &[("本", true)], &[("ほん", true, &[1])], &["n"], &[], &["book"]),
        w(29, &[("映画", true)], &[("えいが", true, &[0])], &["n"], &[], &["movie"]),
        w(30, &[("おいしい", true), ("美味しい", true)], &[("おいしい", true, &[0])], &["adj-i"], &["uk"], &["delicious"]),
    ]
}

async fn dict() -> (Dictionary, Arc<dyn StorageBackend>) {
    let db: Arc<dyn StorageBackend> = Arc::new(NativeStorageBackend::open_in_memory().unwrap());
    let body = serde_json::to_vec(&json!({ "version": "3", "words": words() })).unwrap();
    let info = import_jmdict(&body[..], &*db, "test", "CC BY-SA 4.0").await.unwrap();
    assert_eq!(info.entries, 30);
    assert_eq!(info.format, 2);
    assert!(info.pitch, "pitch accents in the data are recorded");
    (Dictionary::open(db.clone()).await.unwrap().unwrap(), db)
}

#[tokio::test]
async fn a_compound_is_found_from_any_of_its_characters() {
    let (d, _db) = dict().await;
    for idx in [0usize, 1, 2] {
        let l = d.lookup("新幹線に乗る", idx, None).await.unwrap();
        let t = l.token.unwrap_or_else(|| panic!("no token for click {idx}"));
        assert_eq!((t.start, t.end, t.surface.as_str()), (0, 3, "新幹線"), "click {idx}");
        assert_eq!(l.entries[0].expression, "新幹線");
        assert_eq!(l.entries[0].reading, "しんかんせん");
    }
    // the shorter words stay reachable
    let l = d.lookup("新幹線に乗る", 1, None).await.unwrap();
    let alts: Vec<&str> = l.alternatives.iter().map(|a| a.surface.as_str()).collect();
    assert!(alts.contains(&"幹線") && alts.contains(&"幹"), "{alts:?}");
    let forced = d.lookup("新幹線に乗る", 1, Some((1, 3))).await.unwrap();
    assert_eq!(forced.token.unwrap().surface, "幹線");
    assert_eq!(forced.entries[0].expression, "幹線");
    // a click on a particle is the particle, not the word before
    let l = d.lookup("新幹線に乗る", 3, None).await.unwrap();
    assert_eq!(l.token.unwrap().surface, "に");
}

#[tokio::test]
async fn an_inflected_verb_gives_its_dictionary_form_and_the_chain() {
    let (d, _db) = dict().await;
    let text = "彼は食べさせられたくなかった";
    for idx in [2usize, 5, 9, 13] {
        let l = d.lookup(text, idx, None).await.unwrap();
        let t = l.token.expect("token");
        assert_eq!(t.surface, "食べさせられたくなかった", "click {idx}");
        let e = &l.entries[0];
        assert_eq!((e.expression.as_str(), e.reading.as_str()), ("食べる", "たべる"));
        assert_eq!(e.deinflection, vec!["caus", "pass", "tai", "neg", "past"]);
    }
    for (text, surface, lemma) in [
        ("本を読んでいた", "読んでいた", "読む"),
        ("映画を見ていませんでした", "見ていませんでした", "見る"),
        ("学校に行って", "行って", "行く"),
        ("水を飲みたい", "飲みたい", "飲む"),
        ("日本語を話せる", "話せる", "話す"),
        ("手紙を書かれた", "書かれた", "書く"),
        ("勉強している", "している", "する"),
        ("明日来なかった", "来なかった", "来る"),
        ("高くなかった", "高くなかった", "高い"),
    ] {
        let idx = text.chars().position(|c| surface.starts_with(c)).unwrap();
        let idx = text.char_indices().map(|(b, _)| b).position(|b| text[b..].starts_with(surface)).unwrap_or(idx);
        let l = d.lookup(text, idx, None).await.unwrap();
        let t = l.token.unwrap_or_else(|| panic!("no token in {text}"));
        assert_eq!(t.surface, surface, "{text}");
        assert_eq!(l.entries[0].expression, lemma, "{text}");
        assert!(!l.entries[0].deinflection.is_empty() || surface == lemma, "{text}");
    }
}

#[tokio::test]
async fn a_form_the_dictionary_entry_cannot_take_is_not_offered() {
    let (d, _db) = dict().await;
    // 書く is a plain godan く verb: 書って is not a form of it
    let l = d.lookup("書って", 0, None).await.unwrap();
    assert!(l.entries.iter().all(|e| e.expression != "書く"), "{:?}", l.entries.iter().map(|e| &e.expression).collect::<Vec<_>>());
    // …while 行って is 行く's
    let l = d.lookup("行って", 0, None).await.unwrap();
    assert_eq!(l.entries[0].expression, "行く");
}

#[tokio::test]
async fn several_entries_share_a_reading_best_first_and_each_keeps_its_own_pitch() {
    let (d, _db) = dict().await;
    let l = d.lookup("はしを渡る", 0, None).await.unwrap();
    let e: Vec<(&str, Vec<u8>)> = l.entries.iter().map(|e| (e.headword.as_str(), e.pitch.first().map(|p| p.downsteps.clone()).unwrap_or_default())).collect();
    assert_eq!(e.len(), 3, "{e:?}");
    // the two common words come before the rare one
    assert_eq!(e[2].0, "端");
    assert!(e[..2].iter().any(|(h, p)| *h == "橋" && *p == vec![2]) && e[..2].iter().any(|(h, p)| *h == "箸" && *p == vec![1]), "{e:?}");
}

#[tokio::test]
async fn pitch_readings_and_senses_are_in_the_answer() {
    let (d, _db) = dict().await;
    let l = d.lookup("今日は", 0, None).await.unwrap();
    let e = &l.entries[0];
    assert_eq!(e.expression, "今日");
    assert_eq!(e.reading, "きょう");
    assert_eq!(e.readings.iter().map(|r| (r.text.as_str(), r.downsteps.clone())).collect::<Vec<_>>(), vec![("きょう", vec![1]), ("こんにち", vec![0])]);
    assert_eq!(e.senses[0].pos, vec!["n-adv", "n-t"]);
    assert_eq!(e.senses[0].glosses, vec!["today"]);
    assert!(e.common);
    // the usually-kana word is found by its kana, with its kanji form listed
    let l = d.lookup("ありがとう", 0, None).await.unwrap();
    assert_eq!(l.entries[0].headword, "有難う");
    assert_eq!(l.entries[0].expression, "ありがとう");
    assert_eq!(l.entries[0].forms.iter().map(|f| f.text.as_str()).collect::<Vec<_>>(), vec!["有難う"]);
    // the legacy flat answer still carries what the flashcards need
    let flat = d.lookup_at("今日は", 0).await.unwrap().unwrap();
    assert_eq!((flat.expression.as_str(), flat.reading.as_str(), flat.matched.as_str()), ("今日", "きょう", "今日"));
}

#[tokio::test]
async fn nothing_to_look_up_is_an_empty_answer_not_an_error() {
    let (d, _db) = dict().await;
    assert!(d.lookup("今日、学校へ", 2, None).await.unwrap().token.is_none(), "punctuation");
    assert!(d.lookup("今日", 99, None).await.unwrap().token.is_none(), "out of range");
    assert!(d.lookup("ぬぬぬぬ", 1, None).await.unwrap().entries.is_empty(), "unknown word");
    assert!(d.lookup_at("毎日", 0).await.unwrap().is_none());
}

#[tokio::test]
async fn a_sentence_is_cut_into_words() {
    let (d, _db) = dict().await;
    let seg = d.segment("彼は日本語を勉強していた。").await.unwrap();
    let s: Vec<(&str, Option<&str>)> = seg.iter().map(|s| (s.span.surface.as_str(), s.entry.as_ref().map(|e| e.expression.as_str()))).collect();
    assert_eq!(
        s,
        vec![("彼", Some("彼")), ("は", Some("は")), ("日本語", Some("日本語")), ("を", Some("を")), ("勉強", Some("勉強")), ("していた", Some("する")), ("。", None)],
        "{s:?}"
    );
}

#[tokio::test]
async fn a_long_line_stays_fast() {
    let (d, _db) = dict().await;
    let line = "彼は新幹線に乗って学校に行って日本語を勉強していたが、今日は映画を見ていませんでした。".repeat(3);
    let t = std::time::Instant::now();
    let l = d.lookup(&line, 40, None).await.unwrap();
    assert!(l.token.is_some());
    assert!(t.elapsed().as_millis() < 2000, "{:?}", t.elapsed());
}

#[tokio::test]
async fn an_installation_from_an_older_version_is_reported_as_outdated() {
    let db: Arc<dyn StorageBackend> = Arc::new(NativeStorageBackend::open_in_memory().unwrap());
    db.put("dict_meta", "info", &json!({"version": "2026-12-07", "license": "CC BY-SA 4.0", "entries": 1, "languages": ["eng"]})).await.unwrap();
    let d = Dictionary::open(db.clone()).await.unwrap().unwrap();
    assert!(!d.is_current());
    let info = immersion_core::dict_install::installed(&*db).await.unwrap();
    assert_eq!(info.format, 1);
    let m = immersion_core::dict_install::DictManifest { version: "2026-12-07".into(), url: "https://x.test/d".into(), sha256: "0".repeat(64), size_bytes: 1, license: "x".into(), languages: vec![], compression: None, pitch: false };
    assert!(immersion_core::dict_install::update_available(&info, &m), "an old layout is always offered again, whatever the version");
}

/// The real asset (path in `DICT_ASSET`, a `jmdict.json.gz` of this project). Run with `--ignored`.
#[tokio::test]
#[ignore = "needs the real dictionary asset"]
async fn the_real_dictionary_reads_real_sentences() {
    let path = std::env::var("DICT_ASSET").expect("DICT_ASSET=/path/to/jmdict.json.gz");
    let db: Arc<dyn StorageBackend> = Arc::new(NativeStorageBackend::open_in_memory().unwrap());
    let t = std::time::Instant::now();
    let raw = std::process::Command::new("gzip").args(["-dc", &path]).output().expect("gzip").stdout;
    let info = import_jmdict(&raw[..], &*db, "real", "CC BY-SA 4.0").await.unwrap();
    println!("imported {} entries in {:?}", info.entries, t.elapsed());
    let d = Dictionary::open(db).await.unwrap().unwrap();
    let cases: &[(&str, &str, &str)] = &[
        ("新幹線に乗って東京へ行く", "新幹線", "新幹線"),
        ("彼女は毎日日本語を勉強している", "日本語", "日本語"),
        ("あの人は食べさせられたくなかった", "食べさせられたくなかった", "食べる"),
        ("昨日は映画を見ていませんでした", "見ていませんでした", "見る"),
        ("この本はとても面白かった", "面白かった", "面白い"),
        ("そんなこと言わないでください", "言わないで", "言う"),
        ("一生懸命頑張ります", "一生懸命", "一生懸命"),
        ("電車に乗り遅れてしまった", "乗り遅れてしまった", "乗り遅れる"),
        ("お前を許さない", "許さない", "許す"),
        ("ありがとうございました", "ありがとうございました", "ありがとうございました"),
        ("今日は天気がいいですね", "今日", "今日"),
        ("国際連合の会議", "国際連合", "国際連合"),
        ("東京大学に入りたい", "東京大学", "東京大学"),
    ];
    for (text, surface, lemma) in cases {
        let start = text[..text.find(surface).unwrap()].chars().count();
        let t = std::time::Instant::now();
        // click on the last character of the word: the segmenter must still return the whole word
        let idx = &(start + surface.chars().count() - 1);
        let l = d.lookup(text, *idx, None).await.unwrap();
        let tok = l.token.as_ref().map(|t| t.surface.as_str()).unwrap_or("-");
        let e = l.entries.first();
        println!(
            "{text} [{idx}] -> {tok} / {} 【{}】 pitch={:?} {:?} ({} entries, {:?}) {:?}",
            e.map(|e| e.expression.as_str()).unwrap_or("-"),
            e.map(|e| e.reading.as_str()).unwrap_or("-"),
            e.map(|e| e.pitch.iter().map(|p| p.downsteps.clone()).collect::<Vec<_>>()),
            e.and_then(|e| e.senses.first()).map(|s| s.glosses.clone()),
            l.entries.len(),
            t.elapsed(),
            e.map(|e| e.deinflection.clone()),
        );
        assert_eq!(tok, *surface, "{text}");
        assert_eq!(e.map(|e| e.expression.as_str()), Some(*lemma), "{text}");
    }
}

/// Prints how the real dictionary cuts typical subtitle lines, to be read by a human (no assertions).
#[tokio::test]
#[ignore = "needs the real dictionary asset"]
async fn the_real_dictionary_cuts_subtitle_lines() {
    let path = std::env::var("DICT_ASSET").expect("DICT_ASSET=/path/to/jmdict.json.gz");
    let db: Arc<dyn StorageBackend> = Arc::new(NativeStorageBackend::open_in_memory().unwrap());
    let raw = std::process::Command::new("gzip").args(["-dc", &path]).output().expect("gzip").stdout;
    import_jmdict(&raw[..], &*db, "real", "CC BY-SA 4.0").await.unwrap();
    let d = Dictionary::open(db).await.unwrap().unwrap();
    for line in std::env::var("LINES").unwrap_or_default().split('|').filter(|l| !l.is_empty()) {
        let seg = d.segment(line).await.unwrap();
        let out: Vec<String> = seg
            .iter()
            .map(|s| match &s.entry {
                Some(e) if e.expression != s.span.surface => format!("{}→{}", s.span.surface, e.expression),
                _ => s.span.surface.clone(),
            })
            .collect();
        println!("{line}\n   {}", out.join(" | "));
    }
}

/// Lines whose cut was checked by hand against the real dictionary (`LINES=… cargo test … the_real_dictionary_cuts`).
#[tokio::test]
#[ignore = "needs the real dictionary asset"]
async fn the_real_dictionary_keeps_its_hand_checked_cuts() {
    let path = std::env::var("DICT_ASSET").expect("DICT_ASSET=/path/to/jmdict.json.gz");
    let db: Arc<dyn StorageBackend> = Arc::new(NativeStorageBackend::open_in_memory().unwrap());
    let raw = std::process::Command::new("gzip").args(["-dc", &path]).output().expect("gzip").stdout;
    import_jmdict(&raw[..], &*db, "real", "CC BY-SA 4.0").await.unwrap();
    let d = Dictionary::open(db).await.unwrap().unwrap();
    for (line, expected) in [
        ("フリーレンは魔法使いだった", "フリーレン | は | 魔法使い | だった"),
        ("その魔族を倒すためにここまで来たんだ", "その | 魔族 | を | 倒す | ために | ここ | まで | 来た→来る | んだ"),
        ("ご飯を食べに行こうよ", "ご飯 | を | 食べ→食べる | に | 行こう→行く | よ"),
        ("今日は天気がいいですね", "今日 | は | 天気 | が | いい | です | ね"),
        ("彼は医者になりたいと言った", "彼 | は | 医者 | に | なりたい→なる | と | 言った→言う"),
        ("友達と映画を見に行った", "友達 | と | 映画 | を | 見→見る | に | 行った→行く"),
        ("俺はもう逃げない、絶対に", "俺 | は | もう | 逃げない→逃げる | 、 | 絶対に"),
        ("行かなきゃいけないんだ", "行かなきゃ→行く | いけない | んだ"),
        ("お願いだから死なないで", "お願い | だ | から | 死なないで→死ぬ"),
        ("新幹線で大阪まで行きたかった", "新幹線 | で | 大阪 | まで | 行きたかった→行く"),
        ("僕の名前はナルトだ", "僕 | の | 名前 | は | ナルト | だ"),
    ] {
        let seg = d.segment(line).await.unwrap();
        let got: Vec<String> = seg
            .iter()
            .map(|s| match &s.entry {
                Some(e) if e.expression != s.span.surface => format!("{}→{}", s.span.surface, e.expression),
                _ => s.span.surface.clone(),
            })
            .collect();
        assert_eq!(got.join(" | "), expected, "{line}");
    }
}

/// The asset built with the Kanjium accents: the common words have a pitch (`EXPECT_PITCH=1`).
#[tokio::test]
#[ignore = "needs the real dictionary asset"]
async fn the_real_dictionary_has_pitch_when_it_should() {
    if std::env::var("EXPECT_PITCH").is_err() {
        return;
    }
    let path = std::env::var("DICT_ASSET").expect("DICT_ASSET=/path/to/jmdict.json.gz");
    let db: Arc<dyn StorageBackend> = Arc::new(NativeStorageBackend::open_in_memory().unwrap());
    let raw = std::process::Command::new("gzip").args(["-dc", &path]).output().expect("gzip").stdout;
    let info = import_jmdict(&raw[..], &*db, "real", "CC BY-SA 4.0").await.unwrap();
    assert!(info.pitch, "the asset carries pitch accents");
    let d = Dictionary::open(db).await.unwrap().unwrap();
    let mut with = 0;
    let words = ["食べる", "飲む", "学校", "日本語", "猫", "犬", "先生", "今日", "新幹線", "友達"];
    for w in words {
        let l = d.lookup(w, 0, None).await.unwrap();
        let p = l.entries.first().map(|e| e.pitch.clone()).unwrap_or_default();
        println!("{w}: {:?}", p.iter().map(|p| (p.reading.as_str(), p.downsteps.clone())).collect::<Vec<_>>());
        if !p.is_empty() {
            with += 1;
        }
    }
    assert!(with >= 8, "only {with}/{} common words have a pitch accent", words.len());
}
