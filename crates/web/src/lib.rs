//! WebAssembly bindings of the immersion core. **No UI**: a string-in / string-out API (JSON), exactly the contract of the
//! desktop IPC.
//!
//! ```js
//! import init, { init_core, invoke } from "./pkg/immersion_web.js";
//! await init();                                   // loads the .wasm
//! await init_core({ licensePublicKey: "<base64 32 bytes>", onEvent: (name, json) => {}, storage: myAdapter });
//! const status = JSON.parse(await invoke("app_status", "{}"));
//! ```
#![cfg(target_arch = "wasm32")]
// wasm32 is single-threaded: the platform traits are not `Send`/`Sync` here (see `immersion_platform::SendSync`), so `Arc` is only a shared pointer.
#![allow(clippy::arc_with_non_send_sync)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD, Engine};
use immersion_commands::{App, Config, KvLicenseStorage};
use immersion_core::store::Db;
use immersion_platform::{Clock, EventSink, HttpClient, HttpOptions, NoopEventSink, WasmClock, WasmEventSink, WasmHttpClient, WasmStorageBackend};
use js_sys::{Function, Object, Reflect};
use wasm_bindgen::prelude::*;

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn prop(obj: &JsValue, name: &str) -> Option<JsValue> {
    Reflect::get(obj, &name.into()).ok().filter(|v| !v.is_undefined() && !v.is_null())
}

fn random_id() -> String {
    // 128 bits from Math.random: unique per installation, not a secret
    (0..32).map(|_| format!("{:x}", (js_sys::Math::random() * 16.0) as u8)).collect()
}

/// Prepares the core. `config` is a JS object:
/// * `licensePublicKey` (required): base64 of the 32-byte Ed25519 public key that verifies Supporter licences;
/// * `dictionaryStorage` (optional): a second adapter for the dictionary only (immutable once installed); defaults to `storage`;
/// * `storage` (optional): `{ load(collection) -> Promise<string|null>, save(collection, json) -> Promise }` to persist
///   data (OPFS / IndexedDB); without it everything lives in memory;
/// * `onEvent` (optional): `(event: string, payloadJson: string) => void`;
/// * `anilistEndpoint`, `idMapEndpoint`, `translateEndpoint`, `jimakuEndpoint`, `ajattEndpoint`, `dictManifestUrl`, `devKeys`, `installId`, `env` (object of development flags): optional.
///
/// No network request is made here (C1).
#[wasm_bindgen]
pub async fn init_core(config: JsValue) -> Result<(), JsValue> {
    let key = prop(&config, "licensePublicKey").and_then(|v| v.as_string()).ok_or_else(|| JsValue::from_str("init_core: `licensePublicKey` (base64, 32 bytes) is required"))?;
    let key: [u8; 32] = STANDARD
        .decode(key.trim())
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| JsValue::from_str("init_core: `licensePublicKey` must be base64 of exactly 32 bytes"))?;
    let mut cfg = Config::new(key, prop(&config, "installId").and_then(|v| v.as_string()).unwrap_or_else(random_id));
    cfg.anilist_endpoint = prop(&config, "anilistEndpoint").and_then(|v| v.as_string());
    if let Some(u) = prop(&config, "dictManifestUrl").and_then(|v| v.as_string()) {
        cfg.dict_manifest_url = u;
    }
    if let Some(u) = prop(&config, "idMapEndpoint").and_then(|v| v.as_string()) {
        cfg.id_map_endpoint = u;
    }
    if let Some(u) = prop(&config, "jimakuEndpoint").and_then(|v| v.as_string()) {
        cfg.jimaku_endpoint = u;
    }
    if let Some(u) = prop(&config, "ajattEndpoint").and_then(|v| v.as_string()) {
        cfg.ajatt_endpoint = u;
    }
    if let Some(u) = prop(&config, "translateEndpoint").and_then(|v| v.as_string()) {
        cfg.translate_endpoint = u;
    }
    cfg.dev_keys = prop(&config, "devKeys").and_then(|v| v.as_bool()).unwrap_or(false);
    if let Some(env) = prop(&config, "env") {
        cfg.env = Arc::new(move |k: &str| prop(&env, k).and_then(|v| v.as_string()));
    }
    let storage: Db = match prop(&config, "storage") {
        Some(adapter) => Arc::new(WasmStorageBackend::with_adapter(adapter)),
        None => Arc::new(WasmStorageBackend::in_memory()),
    };
    // the dictionary (≈ 80 MB once installed) has its own storage, written once at installation and never by other writes
    let dictionary: Db = match prop(&config, "dictionaryStorage") {
        Some(adapter) => Arc::new(WasmStorageBackend::with_adapter(adapter)),
        None => storage.clone(),
    };
    let events: Arc<dyn EventSink> = match prop(&config, "onEvent").and_then(|f| f.dyn_into::<Function>().ok()) {
        Some(f) => Arc::new(WasmEventSink::new(f)),
        None => Arc::new(NoopEventSink),
    };
    let http: Arc<dyn HttpClient> = Arc::new(WasmHttpClient);
    let clock: Arc<dyn Clock> = Arc::new(WasmClock);
    let app = App::new(cfg, storage.clone(), dictionary, http, clock, events, Arc::new(KvLicenseStorage(storage))).await.map_err(|e| JsValue::from_str(&e))?;
    APP.with(|a| *a.borrow_mut() = Some(Rc::new(app)));
    Ok(())
}

/// Runs a command: `command` is its name (`app_status`, `install_addon`, `load_dictionary`, `check_license`, …),
/// `payload` a JSON object; the answer is JSON text. Errors are plain strings (`supporter_feature:<key>` for a locked feature).
#[wasm_bindgen]
pub async fn invoke(command: String, payload: String) -> Result<String, JsValue> {
    let app = APP.with(|a| a.borrow().clone()).ok_or_else(|| JsValue::from_str("init_core has not been called"))?;
    app.invoke(&command, &payload).await.map_err(|e| JsValue::from_str(&e))
}

#[wasm_bindgen]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

// ---- diagnostics: exercised by scripts/wasm-smoke-test.mjs to test each platform implementation on its own ----

/// `WasmClock`: Unix milliseconds.
#[wasm_bindgen]
pub fn clock_now_ms() -> f64 {
    WasmClock.now_ms() as f64
}

/// `WasmClock::sleep`: resolves after `ms` milliseconds; returns the elapsed monotonic milliseconds.
#[wasm_bindgen]
pub async fn clock_sleep(ms: u32) -> f64 {
    let t0 = WasmClock.now_millis();
    WasmClock.sleep(u64::from(ms)).await;
    (WasmClock.now_millis() - t0) as f64
}

/// `WasmEventSink`: emits `count` events through `callback`.
#[wasm_bindgen]
pub fn emit_test_events(callback: Function, count: u32) {
    let sink = WasmEventSink::new(callback);
    for i in 0..count {
        sink.emit("test-event", &serde_json::json!({ "n": i }));
    }
}

/// `WasmHttpClient::get`: returns `{ "status": 200, "body": "…" }` as JSON, or rejects with the error.
#[wasm_bindgen]
pub async fn http_get_for_test(url: String, timeout_ms: u32, max_bytes: f64) -> Result<String, JsValue> {
    let opts = HttpOptions::default().timeout(u64::from(timeout_ms)).max_bytes(max_bytes as u64);
    match WasmHttpClient.get(&url, &opts).await {
        Ok(r) => Ok(serde_json::json!({ "status": r.status, "body": String::from_utf8_lossy(&r.body) }).to_string()),
        Err(e) => Err(JsValue::from_str(&e.to_string())),
    }
}

/// Builds a JS object `{ name: value }` (helper for tests).
#[wasm_bindgen]
pub fn _noop() -> Object {
    Object::new()
}
