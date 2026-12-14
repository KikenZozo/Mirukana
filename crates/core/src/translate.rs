//! Machine translation of one subtitle sentence, **only when the user turned it on and accepted the warning**.
//!
//! The sentence is sent to a third-party service (MyMemory, `api.mymemory.translated.net`: documented, free, no key).
//! That is the only thing this module ever sends, it sends it only when [`Translator::translate`] is called (the host
//! calls it after checking the user's consent), and every answer is stored locally so a sentence is never sent twice.
//! A translation track from an addon is always preferred to this (offline, written by a person); this is the fallback.
//!
//! MyMemory limits (from its documentation, checked against the live service): 500 bytes of text per request and a
//! daily quota per client. When the quota is spent it answers `responseStatus` 429 with a message in `translatedText`
//! (not a translation!), which is detected here and turned into an error rather than shown as if it were one.

use std::sync::Arc;

use immersion_platform::{HttpClient, HttpOptions};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::store::Ctx;

/// Where the project points by default. Override with `IMMERSION_TRANSLATE_ENDPOINT` (tests, mirrors).
pub const DEFAULT_ENDPOINT: &str = "https://api.mymemory.translated.net";
/// Shown to the user before they accept: what is sent, to whom.
pub const PROVIDER_NAME: &str = "MyMemory";
/// The service refuses anything longer.
pub const MAX_TEXT_BYTES: usize = 500;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TranslateError {
    #[error("nothing to translate")]
    Empty,
    #[error("this sentence is too long for the translation service (500 bytes at most)")]
    TooLong,
    #[error("`{0}` is not a supported target language (two letters, e.g. `fr`, `en`)")]
    BadTarget(String),
    #[error("the free quota of the translation service is used up for today")]
    QuotaExhausted,
    #[error("the translation service could not be reached: {0}")]
    Network(String),
    #[error("the translation service answered something unusable: {0}")]
    Service(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Translation {
    pub text: String,
    pub target: String,
    pub provider: &'static str,
    /// True when the answer came from the local store: nothing was sent.
    pub cached: bool,
}

#[derive(Clone)]
pub struct Translator {
    ctx: Ctx,
    http: Arc<dyn HttpClient>,
    endpoint: String,
}

/// A two-letter ISO 639-1 code, lower-case. Japanese is the source: translating into it is meaningless.
pub fn normalize_target(t: &str) -> Result<String, TranslateError> {
    let t = t.trim().to_ascii_lowercase();
    if t.len() == 2 && t.bytes().all(|b| b.is_ascii_lowercase()) && t != "ja" {
        Ok(t)
    } else {
        Err(TranslateError::BadTarget(t))
    }
}

impl Translator {
    pub fn new(ctx: Ctx, http: Arc<dyn HttpClient>, endpoint: &str) -> Self {
        Self { ctx, http, endpoint: endpoint.trim_end_matches('/').to_string() }
    }

    /// Whether `text` has already been translated into `target` (answerable without any request).
    pub async fn cached(&self, text: &str, target: &str) -> Option<String> {
        let doc = self.ctx.db.get("translations", &key(text, target)).await.ok().flatten()?;
        doc["t"].as_str().map(String::from)
    }

    pub async fn translate(&self, text: &str, target: &str) -> Result<Translation, TranslateError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(TranslateError::Empty);
        }
        if text.len() > MAX_TEXT_BYTES {
            return Err(TranslateError::TooLong);
        }
        let target = normalize_target(target)?;
        if let Some(t) = self.cached(text, &target).await {
            return Ok(Translation { text: t, target, provider: PROVIDER_NAME, cached: true });
        }
        let mut u = url::Url::parse(&format!("{}/get", self.endpoint)).map_err(|e| TranslateError::Service(format!("invalid endpoint: {e}")))?;
        if !matches!(u.scheme(), "http" | "https") {
            return Err(TranslateError::Service("the endpoint must be http(s)".into()));
        }
        u.query_pairs_mut().append_pair("q", text).append_pair("langpair", &format!("ja|{target}"));
        let resp = self.http.get(u.as_str(), &HttpOptions::default().timeout(10_000).max_bytes(256 * 1024)).await.map_err(|e| TranslateError::Network(e.to_string()))?;
        if resp.status == 429 {
            return Err(TranslateError::QuotaExhausted);
        }
        if !resp.is_success() {
            return Err(TranslateError::Network(format!("HTTP {}", resp.status)));
        }
        let translated = parse_answer(&resp.body)?;
        let _ = self.ctx.db.put("translations", &key(text, &target), &json!({ "t": translated, "at": self.ctx.now() })).await;
        Ok(Translation { text: translated, target, provider: PROVIDER_NAME, cached: false })
    }
}

fn key(text: &str, target: &str) -> String {
    let h: String = Sha256::digest(text.as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("mymemory:ja:{target}:{h}")
}

/// `{"responseData":{"translatedText":…},"responseStatus":200|"403"|429,…}` → the translation, or why there is none.
fn parse_answer(body: &[u8]) -> Result<String, TranslateError> {
    let v: Value = serde_json::from_slice(body).map_err(|e| TranslateError::Service(e.to_string()))?;
    // the status is a number or a string depending on the case
    let status = match &v["responseStatus"] {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    };
    let text = v["responseData"]["translatedText"].as_str().unwrap_or("");
    if status == Some(429) || v["quotaFinished"] == true || text.starts_with("MYMEMORY WARNING") {
        return Err(TranslateError::QuotaExhausted);
    }
    if status != Some(200) {
        let why = v["responseDetails"].as_str().filter(|s| !s.is_empty()).unwrap_or("no details");
        return Err(TranslateError::Service(format!("status {}: {why}", status.map_or("?".into(), |s| s.to_string()))));
    }
    let clean = clean(text);
    if clean.is_empty() {
        return Err(TranslateError::Service("empty translation".into()));
    }
    Ok(clean)
}

/// The service sometimes answers with HTML entities and non-breaking spaces.
fn clean(t: &str) -> String {
    t.replace('\u{a0}', " ").replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_normal_answer_is_cleaned() {
        let b = br#"{"responseData":{"translatedText":"Il fait beau aujourd&#39;hui, n'est-ce pas\u00a0?","match":0.85},"quotaFinished":false,"responseDetails":"","responseStatus":200}"#;
        assert_eq!(parse_answer(b).unwrap(), "Il fait beau aujourd'hui, n'est-ce pas ?");
    }

    #[test]
    fn the_quota_message_is_never_shown_as_a_translation() {
        let warn = br#"{"responseData":{"translatedText":"MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS FOR TODAY."},"responseStatus":429}"#;
        assert_eq!(parse_answer(warn), Err(TranslateError::QuotaExhausted));
        // even if the status were missing or 200
        let odd = br#"{"responseData":{"translatedText":"MYMEMORY WARNING: YOU USED ALL"},"responseStatus":200}"#;
        assert_eq!(parse_answer(odd), Err(TranslateError::QuotaExhausted));
        assert_eq!(parse_answer(br#"{"responseData":{"translatedText":"x"},"quotaFinished":true,"responseStatus":200}"#), Err(TranslateError::QuotaExhausted));
    }

    #[test]
    fn a_string_status_and_a_refusal_are_errors() {
        let b = br#"{"responseData":{"translatedText":"PLEASE SELECT TWO DISTINCT LANGUAGES"},"responseDetails":"PLEASE SELECT TWO DISTINCT LANGUAGES","responseStatus":"403"}"#;
        assert!(matches!(parse_answer(b), Err(TranslateError::Service(m)) if m.contains("403") && m.contains("DISTINCT")));
        assert!(matches!(parse_answer(b"<html>"), Err(TranslateError::Service(_))));
        assert!(matches!(parse_answer(br#"{"responseData":{"translatedText":"  "},"responseStatus":200}"#), Err(TranslateError::Service(_))));
    }

    #[test]
    fn targets_are_two_letters_and_never_japanese() {
        assert_eq!(normalize_target(" FR ").unwrap(), "fr");
        for bad in ["", "fra", "f", "ja", "f1", "fr-FR"] {
            assert!(normalize_target(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn keys_differ_by_text_and_target() {
        assert_ne!(key("a", "fr"), key("b", "fr"));
        assert_ne!(key("a", "fr"), key("a", "en"));
        assert!(key("今日", "fr").len() < 64);
    }
}
