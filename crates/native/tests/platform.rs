//! The platform boundary: `core` logic runs against *any* implementation of the traits (here fakes),
//! which is what makes a web implementation possible later. CA3/CA12: `core` has no direct dependency on
//! SQLite, an HTTP client, Tauri or an async runtime.

use std::cell::RefCell;

use immersion_core::dict_install::{self, DictManifest};
use immersion_platform::{Clock, EventSink, FixedClock, HttpClient, HttpOptions, HttpResponse, NativeStorageBackend, PlatformError, StorageBackend, SystemClock};
use sha2::{Digest, Sha256};

struct FakeHttp {
    manifest: Vec<u8>,
    asset: Vec<u8>,
}

#[async_trait::async_trait]
impl HttpClient for FakeHttp {
    async fn get(&self, url: &str, opts: &HttpOptions) -> Result<HttpResponse, PlatformError> {
        let body = if url.ends_with("manifest.json") { &self.manifest } else if url.ends_with("dict.json") { &self.asset } else { return Ok(HttpResponse { status: 404, body: vec![] }) };
        if opts.max_bytes.is_some_and(|m| body.len() as u64 > m) {
            return Err(PlatformError::TooLarge(opts.max_bytes.unwrap_or(0)));
        }
        Ok(HttpResponse { status: 200, body: body.clone() })
    }
    async fn post(&self, _url: &str, _body: &[u8], _opts: &HttpOptions) -> Result<HttpResponse, PlatformError> {
        Err(PlatformError::Unsupported("post".into()))
    }
}

#[tokio::test]
async fn the_dictionary_installer_runs_on_any_http_client_and_any_storage() {
    let asset = r#"{"words":[{"id":1,"kanji":[{"common":true,"text":"x"}],"kana":[{"text":"y"}],"sense":[{"partOfSpeech":["n"],"gloss":[{"lang":"eng","text":"z"}]}]}]}"#.as_bytes().to_vec();
    let sha: String = Sha256::digest(&asset).iter().map(|b| format!("{b:02x}")).collect();
    let m = DictManifest { version: "1".into(), url: "https://example.test/dict.json".into(), sha256: sha, size_bytes: asset.len() as u64, license: "CC BY-SA 4.0".into(), languages: vec![], compression: None, pitch: false };
    let http = FakeHttp { manifest: serde_json::to_vec(&m).unwrap(), asset };
    let fetched = dict_install::fetch_manifest(&http, "https://example.test/manifest.json").await.unwrap();
    assert_eq!(fetched, m);
    let target = NativeStorageBackend::open_in_memory().unwrap(); // any StorageBackend would do
    assert_eq!(dict_install::install_into(&http, &fetched, &target).await.unwrap().entries, 1);
    // a 404 is an error the caller can explain, not a panic
    assert!(dict_install::fetch_manifest(&http, "https://example.test/missing.json").await.is_err());
}

#[tokio::test]
async fn the_storage_backend_trait_covers_documents_prefixes_counters_and_settings() {
    use serde_json::json;
    let s = NativeStorageBackend::open_in_memory().unwrap();
    assert_eq!(s.get_setting("k").await.unwrap(), None);
    s.put_setting("k", "v").await.unwrap();
    s.put_setting("k", "w").await.unwrap();
    assert_eq!(s.get_setting("k").await.unwrap().as_deref(), Some("w"));
    s.delete_setting("k").await.unwrap();
    assert_eq!(s.get_setting("k").await.unwrap(), None);

    // documents, ordered prefix listing (keys are composed `{scope}:{id}`), isolation between collections
    s.put("c", "000000000002:b", &json!({ "n": 2, "s": "é" })).await.unwrap();
    s.put("c", "000000000002:a", &json!({ "n": 1 })).await.unwrap();
    s.put("c", "000000000010:a", &json!({ "n": 3 })).await.unwrap();
    s.put("other", "000000000002:a", &json!("x")).await.unwrap();
    let rows = s.list("c", "000000000002:").await.unwrap();
    assert_eq!(rows.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec!["000000000002:a", "000000000002:b"]);
    assert_eq!(rows[1].1["s"], "é");
    assert_eq!(s.list("c", "").await.unwrap().len(), 3);
    assert_eq!(s.delete_prefix("c", "000000000002:").await.unwrap(), 2);
    assert_eq!(s.list("c", "").await.unwrap().len(), 1);
    assert!(s.delete("c", "000000000010:a").await.unwrap() && !s.delete("c", "000000000010:a").await.unwrap());

    // counters are per collection
    assert_eq!((s.next_id("a").await.unwrap(), s.next_id("a").await.unwrap(), s.next_id("b").await.unwrap()), (1, 2, 1));
    // put_many writes everything
    let items: Vec<(String, serde_json::Value)> = (0..1000).map(|i| (format!("{i:04}"), json!(i))).collect();
    s.put_many("many", &items).await.unwrap();
    assert_eq!(s.list("many", "").await.unwrap().len(), 1000);
    assert_eq!(s.get("many", "0999").await.unwrap(), Some(json!(999)));
}

#[tokio::test]
async fn clocks_and_event_sinks() {
    assert_eq!(FixedClock(42).now_unix(), 42);
    assert!(SystemClock.now_unix() > 1_700_000_000);
    let t0 = SystemClock.now_millis();
    SystemClock.sleep(20).await;
    assert!(SystemClock.now_millis() >= t0 + 15);
    struct Rec(RefCell<Vec<String>>);
    unsafe impl Sync for Rec {}
    impl EventSink for Rec {
        fn emit(&self, event: &str, payload: &serde_json::Value) {
            self.0.borrow_mut().push(format!("{event}:{payload}"));
        }
    }
    let r = Rec(RefCell::new(vec![]));
    r.emit("word-saved", &serde_json::json!({ "id": 1 }));
    assert_eq!(r.0.borrow()[0], "word-saved:{\"id\":1}");
}

#[test]
fn ca3_ca12_core_has_no_direct_dependency_on_rusqlite_reqwest_tauri_or_tokio() {
    let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/Cargo.toml")).unwrap();
    let deps = toml.split("[dev-dependencies]").next().unwrap().to_lowercase();
    for forbidden in ["rusqlite", "reqwest", "tauri", "tokio", "walkdir"] {
        assert!(!deps.contains(forbidden), "core/Cargo.toml must not depend on `{forbidden}`");
    }
    let src = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/src")).unwrap();
    for f in src.flatten() {
        let text = std::fs::read_to_string(f.path()).unwrap();
        for forbidden in ["tauri::", "rusqlite", "reqwest", "std::fs", "std::net", "std::thread", "tokio::"] {
            assert!(!text.contains(forbidden), "{} references `{forbidden}`", f.path().display());
        }
    }
}
