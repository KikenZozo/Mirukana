mod common;

use immersion_core::anilist::{apply_filter, estimate_jlpt, Catalog, Filter};
use immersion_core::library::{parse_filename, title_score, Library};
use immersion_native::scan_videos;
use immersion_core::study::{pair_bilingual, parse_subtitles, to_webvtt};
use serde_json::json;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

fn media(id: u32, romaji: &str, english: &str, native: &str, genres: &[&str], year: u32) -> serde_json::Value {
    json!({
        "id": id,
        "title": { "romaji": romaji, "english": english, "native": native },
        "coverImage": { "extraLarge": format!("https://img.example/{id}.jpg") },
        "bannerImage": null,
        "description": "A <b>great</b> story.<br>Second line &amp; more",
        "genres": genres, "tags": [{ "name": "School" }],
        "seasonYear": year, "format": "TV", "episodes": 12, "averageScore": 84
    })
}

async fn anilist_with(list: Vec<serde_json::Value>) -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "Page": { "media": list } } }))).mount(&s).await;
    s
}

#[tokio::test]
async fn trending_is_parsed_and_cached_within_the_ttl() {
    let s = anilist_with(vec![media(1, "Sousou no Frieren", "Frieren", "葬送のフリーレン", &["Fantasy", "Drama"], 2023)]).await;
    let c = Catalog::with_endpoint(common::mem().await, common::http(), 3600, &s.uri());
    let first = c.trending(1).await.unwrap();
    assert!(!first.from_cache);
    assert_eq!(first.items[0].title_native, "葬送のフリーレン");
    assert_eq!(first.items[0].description, "A great story.Second line & more");
    assert_eq!(first.items[0].cover_url, "https://img.example/1.jpg");
    assert_eq!(first.items[0].year, Some(2023));

    let second = c.trending(1).await.unwrap();
    assert!(second.from_cache && !second.stale);
    assert_eq!(s.received_requests().await.unwrap().len(), 1, "the second call is served by the SQLite cache");
}

#[tokio::test]
async fn an_expired_cache_is_served_stale_when_the_network_fails() {
    let s = anilist_with(vec![media(1, "A", "A", "A", &["Comedy"], 2020)]).await;
    let db = common::mem().await;
    // TTL 0: every entry is expired as soon as it is stored
    let online = Catalog::with_endpoint(db.clone(), common::http(), 0, &s.uri());
    assert!(!online.trending(1).await.unwrap().stale);

    // same database, network gone
    let offline = Catalog::with_endpoint(db, common::http(), 0, "http://127.0.0.1:1");
    let page = offline.trending(1).await.unwrap();
    assert!(page.stale && page.from_cache);
    assert_eq!(page.items.len(), 1);
}

#[tokio::test]
async fn without_cache_and_without_network_the_error_is_reported() {
    let c = Catalog::with_endpoint(common::mem().await, common::http(), 3600, "http://127.0.0.1:1");
    assert!(c.search("frieren").await.is_err());
}

#[tokio::test]
async fn api_errors_are_reported() {
    let s = MockServer::start().await;
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "errors": [{ "message": "boom" }] }))).mount(&s).await;
    let c = Catalog::with_endpoint(common::mem().await, common::http(), 3600, &s.uri());
    assert!(c.trending(1).await.is_err());
}

#[test]
fn jlpt_estimate_is_a_labelled_heuristic() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let easy = estimate_jlpt(&s(&["Slice of Life", "Comedy"]), &s(&["School", "Kids"]));
    let hard = estimate_jlpt(&s(&["Historical", "Drama"]), &s(&["Samurai", "Politics"]));
    assert!(easy.is_estimate && hard.is_estimate);
    assert!(["N5", "N4"].contains(&easy.level.as_str()), "{easy:?}");
    assert_eq!(hard.level, "N1");
}

#[tokio::test]
async fn local_filters_by_genre_level_and_year() {
    let s = anilist_with(vec![
        media(1, "A", "A", "A", &["Fantasy"], 2023),
        media(2, "B", "B", "B", &["Comedy"], 2019),
        media(3, "C", "C", "C", &["Fantasy", "Comedy"], 2019),
    ]).await;
    let c = Catalog::with_endpoint(common::mem().await, common::http(), 3600, &s.uri());
    let all = c.trending(1).await.unwrap().items;
    assert_eq!(apply_filter(all.clone(), &Filter { genre: Some("fantasy".into()), ..Default::default() }).len(), 2);
    assert_eq!(apply_filter(all.clone(), &Filter { year: Some(2019), ..Default::default() }).len(), 2);
    assert_eq!(apply_filter(all.clone(), &Filter { genre: Some("Comedy".into()), year: Some(2019), ..Default::default() }).len(), 2);
    assert_eq!(apply_filter(all, &Filter { genre: Some("Horror".into()), ..Default::default() }).len(), 0);
}

// ------------------------------------------------------------------ library

#[test]
fn file_names_are_parsed() {
    let p = parse_filename("[SubsPlease] Sousou no Frieren - 05 (1080p) [A1B2C3D4].mkv");
    assert_eq!((p.title.as_str(), p.episode, p.release_group.as_deref()), ("Sousou no Frieren", Some(5), Some("SubsPlease")));

    let p = parse_filename("Chainsaw.Man.S01E07.1080p.WEB-DL.x265.mkv");
    assert_eq!((p.title.as_str(), p.season, p.episode), ("Chainsaw Man", Some(1), Some(7)));

    let p = parse_filename("Perfect Blue 1997 1080p BluRay.mkv");
    assert_eq!((p.title.as_str(), p.episode, p.year), ("Perfect Blue", None, Some(1997)));

    let p = parse_filename("Show_Name_-_12v2_[720p].mp4");
    assert_eq!((p.title.as_str(), p.episode), ("Show Name", Some(12)));

    assert_eq!(parse_filename("episode.mkv").episode, None);
}

#[test]
fn title_scores() {
    assert_eq!(title_score("Sousou no Frieren", "Sousou no Frieren"), 1.0);
    assert!(title_score("Frieren", "Sousou no Frieren") >= 0.6);
    assert_eq!(title_score("Frieren", "One Piece"), 0.0);
    assert_eq!(title_score("", "x"), 0.0);
}

fn make_library_folder() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let show = dir.path().join("Frieren");
    std::fs::create_dir_all(&show).unwrap();
    for f in ["[Grp] Sousou no Frieren - 01 [1080p].mkv", "[Grp] Sousou no Frieren - 02 [1080p].mkv", "notes.txt", "cover.jpg"] {
        std::fs::write(show.join(f), b"x").unwrap();
    }
    std::fs::write(dir.path().join("Unknown Movie 2001.mp4"), b"x").unwrap();
    dir
}

#[test]
fn scanning_lists_only_videos() {
    let dir = make_library_folder();
    assert_eq!(scan_videos(dir.path()).len(), 3);
}

#[tokio::test]
async fn scan_matches_with_anilist_and_stores_the_library() {
    let s = anilist_with(vec![media(154587, "Sousou no Frieren", "Frieren: Beyond Journey's End", "葬送のフリーレン", &["Fantasy"], 2023)]).await;
    let db = common::mem().await;
    let catalog = Catalog::with_endpoint(db.clone(), common::http(), 3600, &s.uri());
    let lib = Library::new(db);
    assert!(lib.is_empty(1).await.unwrap());

    let dir = make_library_folder();
    let report = lib.scan_and_match(1, &scan_videos(dir.path()), &catalog).await.unwrap();
    assert_eq!(report.files_found, 3);
    assert_eq!(report.matched, 2);
    assert_eq!(report.unmatched, 1);

    let items = lib.items(1).await.unwrap();
    assert_eq!(items.len(), 3);
    let frieren: Vec<_> = items.iter().filter(|i| i.anilist_id == Some(154587)).collect();
    assert_eq!(frieren.len(), 2);
    assert_eq!(frieren[0].episode, Some(1));

    // a second scan updates instead of duplicating
    lib.scan_and_match(1, &scan_videos(dir.path()), &catalog).await.unwrap();
    assert_eq!(lib.items(1).await.unwrap().len(), 3);
    // one AniList search per distinct title, not per file
    assert!(s.received_requests().await.unwrap().len() <= 2);
}

#[tokio::test]
async fn scanning_works_offline_files_are_kept_unmatched() {
    let db = common::mem().await;
    let catalog = Catalog::with_endpoint(db.clone(), common::http(), 3600, "http://127.0.0.1:1");
    let lib = Library::new(db);
    let dir = make_library_folder();
    let report = lib.scan_and_match(1, &scan_videos(dir.path()), &catalog).await.unwrap();
    assert_eq!(report.files_found, 3);
    assert_eq!(report.matched, 0);
    assert_eq!(lib.items(1).await.unwrap().len(), 3);
}

// ------------------------------------------------------------------ study

const SRT: &str = "1\r\n00:00:01,000 --> 00:00:03,000\r\n<i>こんにちは</i>\r\n\r\n2\r\n00:00:04,000 --> 00:00:06,500\r\n元気？\r\n\r\nbroken block\r\n\r\n3\r\n00:00:07,000 --> 00:00:07,000\r\nzero length\r\n";

#[test]
fn subtitles_are_parsed_and_converted_to_webvtt() {
    let cues = parse_subtitles(SRT);
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0].text, "こんにちは");
    assert!((cues[1].end - 6.5).abs() < 1e-9);
    let vtt = to_webvtt(&cues);
    assert!(vtt.starts_with("WEBVTT\n\n"));
    assert!(vtt.contains("00:00:01.000 --> 00:00:03.000\nこんにちは"));
    // WebVTT input parses too
    assert_eq!(parse_subtitles(&vtt).len(), 2);
}

#[test]
fn bilingual_pairing_matches_overlapping_cues() {
    let jp = parse_subtitles(SRT);
    let en = parse_subtitles("1\n00:00:00,800 --> 00:00:03,200\nHello\n\n2\n00:00:10,000 --> 00:00:12,000\nUnrelated\n");
    let pairs = pair_bilingual(&jp, &en);
    assert_eq!(pairs.len(), 2);
    assert_eq!(pairs[0].secondary.as_deref(), Some("Hello"));
    assert_eq!(pairs[1].secondary, None);
}

// ------------------------------------------------------------------ dictionary (optional data)

#[tokio::test]
async fn dictionary_is_optional_and_longest_match_wins() {
    use immersion_core::dictionary::Dictionary;
    use immersion_native::dictionary_files::import_file;
    use immersion_platform::{NativeStorageBackend, StorageBackend};
    let dir = tempfile::tempdir().unwrap();
    let db: std::sync::Arc<dyn StorageBackend> = std::sync::Arc::new(NativeStorageBackend::open_in_memory().unwrap());

    assert!(Dictionary::open(db.clone()).await.unwrap().is_none(), "not installed: no error, just None");

    // a user-provided dictionary in the legacy SQLite layout is converted
    let legacy = dir.path().join("dict.sqlite3");
    let conn = rusqlite::Connection::open(&legacy).unwrap();
    conn.execute_batch(
        "CREATE TABLE jmdict_entries (seq_id TEXT PRIMARY KEY, headword TEXT, reading TEXT, is_common INTEGER, pos_summary TEXT, senses_fr TEXT, senses_en TEXT);
         CREATE TABLE jmdict_terms (term TEXT, seq_id TEXT, is_primary INTEGER);
         INSERT INTO jmdict_entries VALUES ('1','学校','がっこう',1,'Noun','[]','[{\"glosses\":[\"school\"]}]');
         INSERT INTO jmdict_entries VALUES ('2','学','がく',0,'Noun','[]','[{\"glosses\":[\"learning\"]}]');
         INSERT INTO jmdict_terms VALUES ('学校','1',1),('がっこう','1',0),('学','2',1);",
    )
    .unwrap();
    drop(conn);
    assert_eq!(import_file(&legacy, &*db).await.unwrap().entries, 2);

    let d = Dictionary::open(db.clone()).await.unwrap().expect("installed");
    let e = d.lookup_at("毎日学校に行く", 2).await.unwrap().unwrap();
    assert_eq!((e.expression.as_str(), e.matched.as_str()), ("学校", "学校"));
    assert_eq!(e.glosses, vec!["school"]);
    assert!(d.lookup_at("毎日学校に行く", 0).await.unwrap().is_none());
    assert!(d.lookup_at("abc", 99).await.unwrap().is_none());

    // import validates the file and changes nothing when it is not a dictionary
    let bogus = dir.path().join("bogus.sqlite3");
    rusqlite::Connection::open(&bogus).unwrap().execute_batch("CREATE TABLE x (a)").unwrap();
    let other: std::sync::Arc<dyn StorageBackend> = std::sync::Arc::new(NativeStorageBackend::open_in_memory().unwrap());
    assert!(import_file(&bogus, &*other).await.is_err());
    assert!(Dictionary::open(other).await.unwrap().is_none());
}

#[test]
fn subtitle_bytes_are_decoded_whatever_the_encoding() {
    use immersion_core::study::decode_bytes;
    assert_eq!(decode_bytes("\u{feff}こんにちは".as_bytes()), "こんにちは");
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("元気ですか");
    assert_eq!(decode_bytes(&sjis), "元気ですか");
    let mut utf16 = vec![0xFF, 0xFE];
    for u in "字幕".encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    assert_eq!(decode_bytes(&utf16), "字幕");
}

#[test]
fn the_ipc_guard_refuses_large_answers() {
    use immersion_core::ipc_guard::{guarded, MAX_IPC_PAYLOAD};
    assert!(guarded(vec!["small"]).is_ok());
    let big = "x".repeat(MAX_IPC_PAYLOAD + 1);
    assert!(guarded(big).is_err());
}

// ------------------------------------------------------------------ ASS → WebVTT (T6)
const ASS: &str = "[Script Info]\nTitle: t\n\n[V4+ Styles]\nFormat: Name, Fontname\nStyle: Default,Arial\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:05.50,0:00:07.00,Default,,0,0,0,,{\\an8\\c&H00FFFF&}こんにちは、{\\k20}世界\\Nline two\nDialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,先に出る, commas kept\nDialogue: 0,0:00:08.00,0:00:09.00,Sign,,0,0,0,,{\\p1}m 0 0 l 10 0 10 10{\\p0}\nComment: 0,0:00:10.00,0:00:11.00,Default,,0,0,0,,ignored\n";

#[test]
fn ass_is_converted_to_vtt_keeping_text_and_timing_only() {
    use immersion_core::study::{detect_format, subtitles_to_vtt, SubFormat};
    assert_eq!(detect_format(ASS), SubFormat::Ass);
    assert_eq!(detect_format("WEBVTT\n\n"), SubFormat::Vtt);
    assert_eq!(detect_format("1\n00:00:01,000 --> 00:00:02,000\nx\n"), SubFormat::Srt);
    let v = subtitles_to_vtt(ASS);
    assert!(v.lossy && v.format == SubFormat::Ass);
    assert_eq!(v.cues, 2, "the drawing and the comment are skipped");
    assert!(v.vtt.starts_with("WEBVTT\n\n"));
    // sorted by start time, commas inside the text kept, override blocks and karaoke removed, \N is a line break
    let first = v.vtt.find("先に出る, commas kept").unwrap();
    let second = v.vtt.find("こんにちは、世界\nline two").unwrap();
    assert!(first < second);
    assert!(v.vtt.contains("00:00:01.000 --> 00:00:03.000") && v.vtt.contains("00:00:05.500 --> 00:00:07.000"));
    assert!(!v.vtt.contains("\\an8") && !v.vtt.contains("{"));
    let srt = subtitles_to_vtt("1\n00:00:01,000 --> 00:00:02,000\nplain\n");
    assert!(!srt.lossy && srt.cues == 1);
    // ASS cues also pair with another language (bilingual display)
    let en = parse_subtitles("1\n00:00:01,200 --> 00:00:02,800\nCommas\n");
    assert_eq!(pair_bilingual(&parse_subtitles(ASS), &en)[0].secondary.as_deref(), Some("Commas"));
}
