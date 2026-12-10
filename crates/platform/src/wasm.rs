//! Web implementations of the platform traits (wasm32 only). Everything goes through the JS global scope
//! (`globalThis.fetch`, `setTimeout`, `performance`, `Date`), so the same code runs in a browser, a worker and Node.js.
//! Single-threaded: no `Send`/`Sync` is required on wasm32 (see [`crate::SendSync`]).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};

use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::{Clock, EventSink, HttpClient, HttpOptions, HttpResponse, Json, PlatformError, StorageBackend};

fn global() -> JsValue {
    js_sys::global().into()
}

fn js_err(e: JsValue) -> String {
    e.as_string().or_else(|| Reflect::get(&e, &"message".into()).ok().and_then(|m| m.as_string())).unwrap_or_else(|| format!("{e:?}"))
}

// ------------------------------------------------------------------ Clock
/// `Date.now()` for the wall clock, `performance.now()` for the monotonic one, `setTimeout` for `sleep`.
#[derive(Debug, Default, Clone, Copy)]
pub struct WasmClock;

#[async_trait::async_trait(?Send)]
impl Clock for WasmClock {
    fn now_unix(&self) -> i64 {
        (js_sys::Date::now() / 1000.0) as i64
    }
    fn now_millis(&self) -> u64 {
        let perf = Reflect::get(&global(), &"performance".into()).ok();
        match perf.and_then(|p| Reflect::get(&p, &"now".into()).ok().and_then(|f| f.dyn_into::<Function>().ok().map(|f| (p, f)))) {
            Some((p, f)) => f.call0(&p).ok().and_then(|v| v.as_f64()).unwrap_or_else(js_sys::Date::now) as u64,
            None => js_sys::Date::now() as u64,
        }
    }
    async fn sleep(&self, millis: u64) {
        let set_timeout: Function = Reflect::get(&global(), &"setTimeout".into()).ok().and_then(|f| f.dyn_into().ok()).expect("setTimeout");
        let promise = Promise::new(&mut |resolve, _| {
            let _ = set_timeout.call2(&JsValue::NULL, &resolve, &JsValue::from_f64(millis as f64));
        });
        let _ = JsFuture::from(promise).await;
    }
}

impl WasmClock {
    /// Unix milliseconds (`Date.now()`).
    pub fn now_ms(&self) -> u64 {
        js_sys::Date::now() as u64
    }
}

// ------------------------------------------------------------------ Events
/// Calls a JS callback `(event: string, payloadJson: string) => void` for every event. Nothing is stored.
pub struct WasmEventSink {
    callback: Function,
}

impl WasmEventSink {
    pub fn new(callback: Function) -> Self {
        Self { callback }
    }
}

impl EventSink for WasmEventSink {
    fn emit(&self, event: &str, payload: &Json) {
        let _ = self.callback.call2(&JsValue::NULL, &JsValue::from_str(event), &JsValue::from_str(&payload.to_string()));
    }
}

// ------------------------------------------------------------------ HTTP
/// `fetch` with an `AbortController` for the timeout. **CORS:** in a browser the target (an addon, AniList, the dictionary
/// host) must allow the page's origin, otherwise `fetch` rejects with an opaque network error (reported as `Network`).
/// Node.js has no CORS.
#[derive(Debug, Default, Clone, Copy)]
pub struct WasmHttpClient;

impl WasmHttpClient {
    async fn request(&self, url: &str, method: &str, body: Option<&[u8]>, opts: &HttpOptions) -> Result<HttpResponse, PlatformError> {
        let g = global();
        let fetch: Function = Reflect::get(&g, &"fetch".into()).ok().and_then(|f| f.dyn_into().ok()).ok_or_else(|| PlatformError::Unsupported("no global fetch".into()))?;
        let init = Object::new();
        Reflect::set(&init, &"method".into(), &method.into()).ok();
        let headers = Object::new();
        for (k, v) in &opts.headers {
            Reflect::set(&headers, &k.as_str().into(), &v.as_str().into()).ok();
        }
        Reflect::set(&init, &"headers".into(), &headers).ok();
        if let Some(b) = body {
            Reflect::set(&init, &"body".into(), &Uint8Array::from(b)).ok();
        }
        // timeout: AbortController + setTimeout (cleared when the request ends)
        let controller = Reflect::get(&g, &"AbortController".into()).ok().and_then(|c| c.dyn_into::<Function>().ok()).and_then(|c| Reflect::construct(&c, &Array::new()).ok());
        let mut timer: Option<(Function, JsValue)> = None;
        if let (Some(ctrl), Some(ms)) = (&controller, opts.timeout_ms) {
            Reflect::set(&init, &"signal".into(), &Reflect::get(ctrl, &"signal".into()).unwrap_or(JsValue::UNDEFINED)).ok();
            let abort: Function = Reflect::get(ctrl, &"abort".into()).ok().and_then(|f| f.dyn_into().ok()).expect("abort");
            let abort_bound = abort.bind0(ctrl);
            let set_timeout: Function = Reflect::get(&g, &"setTimeout".into()).ok().and_then(|f| f.dyn_into().ok()).expect("setTimeout");
            let id = set_timeout.call2(&JsValue::NULL, &abort_bound, &JsValue::from_f64(ms as f64)).map_err(|e| PlatformError::Network(js_err(e)))?;
            timer = Some((Reflect::get(&g, &"clearTimeout".into()).ok().and_then(|f| f.dyn_into().ok()).expect("clearTimeout"), id));
        }
        let outcome = async {
            let promise: Promise = fetch.call2(&JsValue::NULL, &JsValue::from_str(url), &init).map_err(|e| PlatformError::Network(js_err(e)))?.dyn_into().map_err(|_| PlatformError::Network("fetch did not return a promise".into()))?;
            let resp = JsFuture::from(promise).await.map_err(|e| {
                let name = Reflect::get(&e, &"name".into()).ok().and_then(|n| n.as_string()).unwrap_or_default();
                if name == "AbortError" || name == "TimeoutError" { PlatformError::Timeout } else { PlatformError::Network(js_err(e)) }
            })?;
            let status = Reflect::get(&resp, &"status".into()).ok().and_then(|s| s.as_f64()).unwrap_or(0.0) as u16;
            if let (Some(max), Some(len)) = (opts.max_bytes, Reflect::get(&resp, &"headers".into()).ok().and_then(|h| {
                let get: Function = Reflect::get(&h, &"get".into()).ok()?.dyn_into().ok()?;
                get.call1(&h, &"content-length".into()).ok()?.as_string()?.parse::<u64>().ok()
            })) {
                if len > max {
                    return Err(PlatformError::TooLarge(max));
                }
            }
            let ab_promise: Promise = Reflect::get(&resp, &"arrayBuffer".into()).ok().and_then(|f| f.dyn_into::<Function>().ok()).and_then(|f| f.call0(&resp).ok()).and_then(|p| p.dyn_into().ok()).ok_or_else(|| PlatformError::Network("no body".into()))?;
            let buf = JsFuture::from(ab_promise).await.map_err(|e| PlatformError::Network(js_err(e)))?;
            let body = Uint8Array::new(&buf).to_vec();
            if opts.max_bytes.is_some_and(|m| body.len() as u64 > m) {
                return Err(PlatformError::TooLarge(opts.max_bytes.unwrap_or(0)));
            }
            Ok(HttpResponse { status, body })
        }
        .await;
        if let Some((clear, id)) = timer {
            let _ = clear.call1(&JsValue::NULL, &id);
        }
        outcome
    }
}

#[async_trait::async_trait(?Send)]
impl HttpClient for WasmHttpClient {
    async fn get(&self, url: &str, opts: &HttpOptions) -> Result<HttpResponse, PlatformError> {
        self.request(url, "GET", None, opts).await
    }
    async fn post(&self, url: &str, body: &[u8], opts: &HttpOptions) -> Result<HttpResponse, PlatformError> {
        self.request(url, "POST", Some(body), opts).await
    }
}

// ------------------------------------------------------------------ Storage
/// Collections of JSON documents kept **in memory**, persisted through an optional JS adapter
/// `{ load(collection) -> Promise<string|null>, save(collection, json) -> Promise<void> }` that the page implements with
/// OPFS, IndexedDB or anything else (see `web/storage-opfs.js`). Without an adapter nothing survives a reload (tests).
/// A collection is loaded the first time it is touched and saved (whole) after every mutation.
pub struct WasmStorageBackend {
    data: RefCell<BTreeMap<String, BTreeMap<String, Json>>>,
    loaded: RefCell<HashSet<String>>,
    adapter: Option<JsValue>,
}

impl WasmStorageBackend {
    pub fn in_memory() -> Self {
        Self { data: RefCell::new(BTreeMap::new()), loaded: RefCell::new(HashSet::new()), adapter: None }
    }
    pub fn with_adapter(adapter: JsValue) -> Self {
        Self { adapter: Some(adapter), ..Self::in_memory() }
    }

    async fn call_adapter(&self, method: &str, args: &[JsValue]) -> Result<JsValue, PlatformError> {
        let adapter = self.adapter.as_ref().ok_or_else(|| PlatformError::Storage("no adapter".into()))?;
        let f: Function = Reflect::get(adapter, &method.into()).ok().and_then(|f| f.dyn_into().ok()).ok_or_else(|| PlatformError::Storage(format!("the storage adapter has no `{method}`")))?;
        let arr = Array::new();
        for a in args {
            arr.push(a);
        }
        let r = f.apply(adapter, &arr).map_err(|e| PlatformError::Storage(js_err(e)))?;
        match r.dyn_into::<Promise>() {
            Ok(p) => JsFuture::from(p).await.map_err(|e| PlatformError::Storage(js_err(e))),
            Err(v) => Ok(v),
        }
    }

    async fn ensure(&self, collection: &str) -> Result<(), PlatformError> {
        if self.adapter.is_none() || self.loaded.borrow().contains(collection) {
            return Ok(());
        }
        let text = self.call_adapter("load", &[collection.into()]).await?;
        if let Some(t) = text.as_string() {
            let map: BTreeMap<String, Json> = serde_json::from_str(&t).map_err(|e| PlatformError::Storage(format!("corrupted collection `{collection}`: {e}")))?;
            self.data.borrow_mut().insert(collection.to_string(), map);
        }
        self.loaded.borrow_mut().insert(collection.to_string());
        Ok(())
    }

    async fn persist(&self, collection: &str) -> Result<(), PlatformError> {
        if self.adapter.is_none() {
            return Ok(());
        }
        let text = serde_json::to_string(self.data.borrow().get(collection).unwrap_or(&BTreeMap::new())).map_err(|e| PlatformError::Storage(e.to_string()))?;
        self.call_adapter("save", &[collection.into(), text.into()]).await.map(|_| ())
    }
}

fn prefix_range(prefix: &str) -> (std::ops::Bound<String>, std::ops::Bound<String>) {
    (std::ops::Bound::Included(prefix.to_string()), std::ops::Bound::Excluded(format!("{prefix}\u{10FFFF}")))
}

#[async_trait::async_trait(?Send)]
impl StorageBackend for WasmStorageBackend {
    async fn get(&self, collection: &str, key: &str) -> Result<Option<Json>, PlatformError> {
        self.ensure(collection).await?;
        Ok(self.data.borrow().get(collection).and_then(|c| c.get(key)).cloned())
    }
    async fn put(&self, collection: &str, key: &str, value: &Json) -> Result<(), PlatformError> {
        self.ensure(collection).await?;
        self.data.borrow_mut().entry(collection.to_string()).or_default().insert(key.to_string(), value.clone());
        self.persist(collection).await
    }
    async fn put_many(&self, collection: &str, items: &[(String, Json)]) -> Result<(), PlatformError> {
        self.ensure(collection).await?;
        {
            let mut d = self.data.borrow_mut();
            let c = d.entry(collection.to_string()).or_default();
            for (k, v) in items {
                c.insert(k.clone(), v.clone());
            }
        }
        self.persist(collection).await
    }
    async fn delete(&self, collection: &str, key: &str) -> Result<bool, PlatformError> {
        self.ensure(collection).await?;
        let existed = self.data.borrow_mut().get_mut(collection).is_some_and(|c| c.remove(key).is_some());
        if existed {
            self.persist(collection).await?;
        }
        Ok(existed)
    }
    async fn delete_prefix(&self, collection: &str, prefix: &str) -> Result<u64, PlatformError> {
        self.ensure(collection).await?;
        let n = {
            let mut d = self.data.borrow_mut();
            let Some(c) = d.get_mut(collection) else { return Ok(0) };
            let keys: Vec<String> = c.range(prefix_range(prefix)).map(|(k, _)| k.clone()).collect();
            for k in &keys {
                c.remove(k);
            }
            keys.len() as u64
        };
        if n > 0 {
            self.persist(collection).await?;
        }
        Ok(n)
    }
    async fn list(&self, collection: &str, prefix: &str) -> Result<Vec<(String, Json)>, PlatformError> {
        self.ensure(collection).await?;
        Ok(self.data.borrow().get(collection).map(|c| c.range(prefix_range(prefix)).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default())
    }
    async fn next_id(&self, collection: &str) -> Result<i64, PlatformError> {
        self.ensure("_counters").await?;
        let next = {
            let mut d = self.data.borrow_mut();
            let c = d.entry("_counters".to_string()).or_default();
            let n = c.get(collection).and_then(|v| v.as_i64()).unwrap_or(0) + 1;
            c.insert(collection.to_string(), Json::from(n));
            n
        };
        self.persist("_counters").await?;
        Ok(next)
    }
}
