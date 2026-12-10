//! Scan, protocol, `Range`, security and end-to-end tests. Fake video files are plain bytes: nothing here needs a real codec
//! (the poster test uses ffmpeg when it is installed and is skipped otherwise).

use std::path::Path;
use std::sync::Arc;

use addon_local_library::config::Config;
use addon_local_library::scan::{clean_title, scan};
use addon_local_library::server::{build_state, router, ADDON_ID};
use addon_protocol::{normalize_base_url, AddonClient, ClientConfig, Manifest};

const SIZE: usize = 4096;

fn write(dir: &Path, rel: &str, bytes: &[u8]) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

fn video_bytes() -> Vec<u8> {
    (0..SIZE).map(|i| (i % 251) as u8).collect()
}

/// A library of 6 videos (+ files that must be ignored) with sidecar subtitles in Japanese and English.
fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let v = video_bytes();
    for name in [
        "Spirited Away (2001) [1080p].mp4",
        "[anilist-1535] Death Note - 01 [1080p][HEVC].mkv",
        "Totoro.1988.BluRay.x264.mp4",
        "Sub test.mp4",
        "Plain name.webm",
        "[Group] Another Show - 02.mkv",
    ] {
        write(d.path(), name, &v);
    }
    write(d.path(), "Sub test.ja.srt", "1\n00:00:01,000 --> 00:00:03,000\n日本語を勉強しています\n\n2\n00:00:04,000 --> 00:00:06,000\nこれは字幕です\n".as_bytes());
    write(d.path(), "Sub test.en.srt", b"1\n00:00:01,000 --> 00:00:03,000\nI am studying Japanese\n\n2\n00:00:04,000 --> 00:00:06,000\nThis is a subtitle\n");
    write(d.path(), "subs/Plain name.jpn.ass", "[Script Info]\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,こんにちは\n".as_bytes());
    write(d.path(), "notes.txt", b"not a video");
    write(d.path(), ".hidden.mp4", &v);
    write(d.path(), "deeper/Deep one.mp4", &v);
    d
}

struct Server {
    base: String,
    _dir: tempfile::TempDir,
}

async fn spawn_with(cfg_edit: impl FnOnce(&mut Config)) -> Server {
    let dir = fixture();
    let mut cfg = Config::new(dir.path().to_path_buf());
    cfg.cache_dir = Some(dir.path().join(".cache-posters"));
    cfg_edit(&mut cfg);
    cfg.validate().unwrap();
    let library = scan(&cfg);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = build_state(&cfg, library, port);
    let app = router(state, &cfg.allowed_origins);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Server { base: format!("http://127.0.0.1:{port}"), _dir: dir }
}

async fn spawn() -> Server {
    spawn_with(|_| {}).await
}

fn get(url: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new().get(url)
}

#[tokio::test]
async fn manifest_is_valid_and_declares_the_resources() {
    let s = spawn().await;
    let text = get(&format!("{}/manifest.json", s.base)).send().await.unwrap().text().await.unwrap();
    let m = Manifest::parse(&text).expect("valid manifest");
    assert_eq!(m.id, ADDON_ID);
    for r in ["catalog", "meta", "stream", "subtitles"] {
        assert!(m.resources.iter().any(|x| x.name.as_str() == r), "missing resource {r}");
    }
    assert!(m.catalogs.iter().any(|c| c.id == "local"));
}

#[tokio::test]
async fn scan_is_non_recursive_by_default_and_cleans_names() {
    let dir = fixture();
    let cfg = Config::new(dir.path().to_path_buf());
    let lib = scan(&cfg);
    let titles: Vec<&str> = lib.items.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(lib.items.len(), 6, "{titles:?}"); // not .hidden, not notes.txt, not deeper/
    assert!(titles.contains(&"Spirited Away") && titles.contains(&"Totoro") && titles.contains(&"Death Note - 01"));
    assert_eq!(lib.items.iter().find(|i| i.title == "Spirited Away").unwrap().year, Some(2001));
    assert_eq!(lib.items.iter().find(|i| i.title == "Totoro").unwrap().year, Some(1988));
    // depth 2 reaches deeper/
    let mut cfg2 = Config::new(dir.path().to_path_buf());
    cfg2.max_depth = 2;
    assert_eq!(scan(&cfg2).items.len(), 7);
    // ids are stable
    assert_eq!(scan(&cfg).items[0].id, lib.items[0].id);
}

#[test]
fn titles_are_cleaned() {
    assert_eq!(clean_title("[Group] Show Name - 03 [1080p][HEVC]").0, "Show Name - 03");
    assert_eq!(clean_title("Spirited.Away.2001.1080p.BluRay.x264"), ("Spirited Away".into(), Some(2001), None));
    assert_eq!(clean_title("Film (1954) [720p]"), ("Film".into(), Some(1954), None));
    assert_eq!(clean_title("[anilist-1535] Death Note").2, Some(1535));
    assert_eq!(clean_title("1080p").0, "1080p"); // never empty
}

#[tokio::test]
async fn catalog_has_at_least_five_entries_and_a_meta_sheet() {
    let s = spawn().await;
    let cat: serde_json::Value = get(&format!("{}/catalog/movie/local.json", s.base)).send().await.unwrap().json().await.unwrap();
    let metas = cat["metas"].as_array().unwrap();
    assert!(metas.len() >= 5, "{}", metas.len());
    let id = metas[0]["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("local:"));
    let m: serde_json::Value = get(&format!("{}/meta/movie/{}.json", s.base, id)).send().await.unwrap().json().await.unwrap();
    assert_eq!(m["meta"]["id"], id);
    assert_eq!(get(&format!("{}/meta/movie/local:ffffffffffffffff.json", s.base)).send().await.unwrap().status(), 404);
    // other catalogues are empty, not errors
    let other: serde_json::Value = get(&format!("{}/catalog/movie/nope.json", s.base)).send().await.unwrap().json().await.unwrap();
    assert!(other["metas"].as_array().unwrap().is_empty());
}

async fn id_of(s: &Server, title: &str) -> String {
    let cat: serde_json::Value = get(&format!("{}/catalog/movie/local.json", s.base)).send().await.unwrap().json().await.unwrap();
    cat["metas"].as_array().unwrap().iter().find(|m| m["name"] == title).unwrap_or_else(|| panic!("no {title}"))["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn stream_returns_a_url_and_the_file_is_served_with_range() {
    let s = spawn().await;
    let id = id_of(&s, "Sub test").await;
    let st: serde_json::Value = get(&format!("{}/stream/movie/{}.json", s.base, id)).send().await.unwrap().json().await.unwrap();
    let url = st["streams"][0]["url"].as_str().expect("a url stream").to_string();
    assert!(url.starts_with(&format!("{}/media/", s.base)));
    assert_eq!(st["streams"][0]["size"], SIZE);

    // whole file
    let all = get(&url).send().await.unwrap();
    assert_eq!(all.status(), 200);
    assert_eq!(all.bytes().await.unwrap().to_vec(), video_bytes());

    // seeking: a byte range → 206 + Content-Range + exactly those bytes
    let part = get(&url).header("Range", "bytes=100-199").send().await.unwrap();
    assert_eq!(part.status(), 206);
    assert_eq!(part.headers()["content-range"], format!("bytes 100-199/{SIZE}"));
    assert_eq!(part.bytes().await.unwrap().to_vec(), video_bytes()[100..200].to_vec());
    // open-ended and suffix ranges
    let tail = get(&url).header("Range", "bytes=4000-").send().await.unwrap();
    assert_eq!(tail.status(), 206);
    assert_eq!(tail.bytes().await.unwrap().len(), SIZE - 4000);
    let suffix = get(&url).header("Range", "bytes=-16").send().await.unwrap();
    assert_eq!(suffix.bytes().await.unwrap().to_vec(), video_bytes()[SIZE - 16..].to_vec());
    // out of range → 416
    assert_eq!(get(&url).header("Range", "bytes=999999-").send().await.unwrap().status(), 416);
}

#[tokio::test]
async fn files_are_served_by_id_only() {
    let s = spawn().await;
    for bad in ["/media/..%2f..%2fCargo.toml", "/media/local:0000000000000000", "/media/%2e%2e", "/subs/nope/0", "/poster/nope.jpg"] {
        let r = get(&format!("{}{bad}", s.base)).send().await.unwrap();
        assert!(r.status() == 404 || r.status() == 400, "{bad} -> {}", r.status());
    }
    // a file that exists on disk but outside the index (depth 1) is not served
    let r = get(&format!("{}/media/deeper%2fDeep one.mp4", s.base)).send().await.unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn subtitles_are_listed_served_and_parsable() {
    let s = spawn().await;
    let id = id_of(&s, "Sub test").await;
    let subs: serde_json::Value = get(&format!("{}/subtitles/movie/{}.json", s.base, id)).send().await.unwrap().json().await.unwrap();
    let list = subs["subtitles"].as_array().unwrap();
    let langs: Vec<&str> = list.iter().map(|x| x["lang"].as_str().unwrap()).collect();
    assert!(langs.contains(&"ja") && langs.contains(&"en"), "{langs:?}");
    let ja_url = list.iter().find(|x| x["lang"] == "ja").unwrap()["url"].as_str().unwrap();
    let en_url = list.iter().find(|x| x["lang"] == "en").unwrap()["url"].as_str().unwrap();
    let ja = immersion_core::study::parse_subtitles(&get(ja_url).send().await.unwrap().text().await.unwrap());
    let en = immersion_core::study::parse_subtitles(&get(en_url).send().await.unwrap().text().await.unwrap());
    assert_eq!(ja.len(), 2);
    assert!(ja[0].text.contains("日本語") && ja[1].text.contains("字幕"));
    assert_eq!(en[0].text, "I am studying Japanese");
    // an ASS file in `subs/` is found and converted by the core's parser
    let pid = id_of(&s, "Plain name").await;
    let p: serde_json::Value = get(&format!("{}/subtitles/movie/{}.json", s.base, pid)).send().await.unwrap().json().await.unwrap();
    assert_eq!(p["subtitles"][0]["lang"], "ja");
    let ass = immersion_core::study::parse_subtitles(&get(p["subtitles"][0]["url"].as_str().unwrap()).send().await.unwrap().text().await.unwrap());
    assert_eq!(ass[0].text, "こんにちは");
}

#[tokio::test]
async fn anilist_tag_and_config_map_link_a_title_to_its_file() {
    let s = spawn_with(|c| {
        c.anilist.insert("42".into(), "Totoro.1988.BluRay.x264.mp4".into());
    })
    .await;
    // by file-name tag
    let a: serde_json::Value = get(&format!("{}/stream/anime/anilist:1535.json", s.base)).send().await.unwrap().json().await.unwrap();
    assert_eq!(a["streams"].as_array().unwrap().len(), 1);
    assert!(a["streams"][0]["title"].as_str().unwrap().contains("Death Note"));
    // by configuration
    let b: serde_json::Value = get(&format!("{}/stream/anime/anilist:42.json", s.base)).send().await.unwrap().json().await.unwrap();
    assert!(b["streams"][0]["title"].as_str().unwrap().contains("Totoro"));
    // unknown title → no source (never "everything")
    let c: serde_json::Value = get(&format!("{}/stream/anime/anilist:999.json", s.base)).send().await.unwrap().json().await.unwrap();
    assert!(c["streams"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn foreign_hosts_and_origins_are_refused() {
    let s = spawn_with(|c| c.allowed_origins = vec!["http://localhost:8080".into()]).await;
    // DNS rebinding: right address, wrong Host
    let r = get(&format!("{}/catalog/movie/local.json", s.base)).header("Host", "evil.example").send().await.unwrap();
    assert_eq!(r.status(), 403);
    // CORS: an allowed origin may read, another one gets no Access-Control-Allow-Origin
    let ok = get(&format!("{}/manifest.json", s.base)).header("Origin", "http://localhost:8080").send().await.unwrap();
    assert_eq!(ok.headers().get("access-control-allow-origin").map(|v| v.to_str().unwrap()), Some("http://localhost:8080"));
    let bad = get(&format!("{}/manifest.json", s.base)).header("Origin", "https://evil.example").send().await.unwrap();
    assert!(bad.headers().get("access-control-allow-origin").is_none());
    // default: no origin allowed at all
    let d = spawn().await;
    let none = get(&format!("{}/manifest.json", d.base)).header("Origin", "http://localhost:8080").send().await.unwrap();
    assert!(none.headers().get("access-control-allow-origin").is_none());
}

#[test]
fn configuration_rejects_unsupported_options() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("config.toml");
    std::fs::write(&f, format!("library_path = {:?}\njellyfin_url = \"http://x\"\n", d.path())).unwrap();
    let err = Config::load(&f).unwrap_err();
    assert!(err.contains("jellyfin_url"), "{err}");
    std::fs::write(&f, "port = 7100\n").unwrap();
    assert!(Config::load(&f).is_err()); // library_path is required
    std::fs::write(&f, "library_path = \"/definitely/not/here\"\n").unwrap();
    assert!(Config::load(&f).unwrap_err().contains("not a folder"));
    std::fs::write(&f, format!("library_path = {:?}\nmax_depth = 3\nport = 7200\n[anilist]\n1535 = \"a.mkv\"\n", d.path())).unwrap();
    let c = Config::load(&f).unwrap();
    assert_eq!((c.max_depth, c.port, c.bind.as_str()), (3, 7200, "127.0.0.1"));
}

#[tokio::test]
async fn end_to_end_with_the_protocol_client() {
    // What the application does: install the manifest, aggregate sources and subtitles for an AniList title.
    let s = spawn().await;
    let base = normalize_base_url(&s.base).unwrap();
    let c = AddonClient::new(Arc::new(immersion_platform::ReqwestHttp::new()), ClientConfig::default());
    assert_eq!(c.manifest(&base).await.unwrap().id, ADDON_ID);
    let cat = c.catalog(&base, "movie", "local").await.unwrap();
    assert!(cat.len() >= 5);
    let st = c.streams(&base, "anime", "anilist:1535").await.unwrap();
    assert_eq!(st.items.len(), 1);
    let url = st.items[0].url.clone().expect("url source");
    assert_eq!(get(&url).header("Range", "bytes=0-9").send().await.unwrap().status(), 206);
    let id = id_of(&s, "Sub test").await;
    let subs = c.subtitles(&base, "movie", &id).await.unwrap();
    assert!(subs.items.len() >= 2);
}

#[tokio::test]
async fn poster_is_extracted_when_ffmpeg_is_installed() {
    if !addon_local_library::server::ffmpeg_available() {
        eprintln!("ffmpeg not installed: poster test skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let video = dir.path().join("Real clip.webm");
    let ok = std::process::Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=160x90:rate=10", "-t", "2", "-c:v", "libvpx"])
        .arg(&video)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        eprintln!("ffmpeg cannot encode webm here: skipped");
        return;
    }
    let mut cfg = Config::new(dir.path().to_path_buf());
    cfg.cache_dir = Some(dir.path().join(".cache"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = router(build_state(&cfg, scan(&cfg), port), &[]);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("http://127.0.0.1:{port}");
    let cat: serde_json::Value = get(&format!("{base}/catalog/movie/local.json")).send().await.unwrap().json().await.unwrap();
    let poster = cat["metas"][0]["poster"].as_str().expect("poster url when ffmpeg is present");
    let r = get(poster).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let b = r.bytes().await.unwrap();
    assert_eq!(&b[..3], &[0xFF, 0xD8, 0xFF], "a JPEG");
}

#[test]
fn the_addon_is_not_wired_into_the_application() {
    // CA7: not preinstalled, not hard-coded, not mentioned in the application.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for dir in ["crates/app-tauri/src", "crates/commands/src", "crates/core/src", "crates/native/src", "crates/web/src", "frontend", "web/app"] {
        for e in walk(&root.join(dir)) {
            let Ok(text) = std::fs::read_to_string(&e) else { continue };
            for needle in ["com.immersion.local", "local-library-addon", "addon-local-library", "addons/local-library", "127.0.0.1:7100"] {
                assert!(!text.contains(needle), "{} mentions `{needle}`", e.display());
            }
        }
    }
    let manifest = std::fs::read_to_string(root.join("crates/app-tauri/Cargo.toml")).unwrap();
    assert!(!manifest.contains("addon-local-library"));
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().map(|n| n == "node_modules" || n == "pkg" || n == "dist").unwrap_or(false) {
                    continue;
                }
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}
