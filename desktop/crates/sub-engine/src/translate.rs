//! Sentence translation (Japanese → the user's language) for the "reveal on hover" strip.
//!
//! Two free, key-less web services are tried in turn: the public Google Translate web endpoint,
//! then MyMemory. Only the subtitle sentence is sent. Failures are reported, never panic.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn get_json(url: &str) -> Result<Value> {
    let mut resp = ureq::get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(8)))
        .build()
        .header("User-Agent", "Mozilla/5.0 Mirukana/4.0")
        .call()
        .context("translation service unreachable")?;
    Ok(resp.body_mut().read_json()?)
}

/// `[[["Hello","こんにちは",…],["world",…]],null,"ja"]` → "Helloworld" (segments joined).
pub fn parse_google(v: &Value) -> Option<String> {
    let segments = v.get(0)?.as_array()?;
    let text: String = segments
        .iter()
        .filter_map(|s| s.get(0).and_then(|t| t.as_str()))
        .collect();
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

pub fn parse_mymemory(v: &Value) -> Option<String> {
    let t = v.get("responseData")?.get("translatedText")?.as_str()?.trim();
    // MyMemory answers with an error sentence in the same field when over quota.
    (!t.is_empty() && !t.to_uppercase().contains("MYMEMORY WARNING")).then(|| t.to_string())
}

/// Translates a Japanese sentence into `target` (ISO code: en, fr, es, de, ru…).
pub fn translate_ja(text: &str, target: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        bail!("empty sentence");
    }
    let q = encode(text);
    let mut errors = Vec::new();

    let google = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=ja&tl={target}&dt=t&q={q}"
    );
    // one quick retry: the public endpoint sometimes drops the first request
    for attempt in 0..2 {
        match get_json(&google) {
            Ok(v) => match parse_google(&v) {
                Some(t) => return Ok(t),
                None => {
                    errors.push("Google: unexpected answer".to_string());
                    break;
                }
            },
            Err(e) if attempt == 1 => errors.push(format!("Google: {e}")),
            Err(_) => {}
        }
    }

    let mm = format!("https://api.mymemory.translated.net/get?q={q}&langpair=ja|{target}");
    match get_json(&mm) {
        Ok(v) => match parse_mymemory(&v) {
            Some(t) => return Ok(t),
            None => errors.push("MyMemory: no result".to_string()),
        },
        Err(e) => errors.push(format!("MyMemory: {e}")),
    }
    bail!("{}", errors.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_google_answer() {
        let v = json!([[["I'm ", "俺は", null, null, 10], ["hungry.", "腹が減った。", null, null, 10]], null, "ja"]);
        assert_eq!(parse_google(&v).as_deref(), Some("I'm hungry."));
        assert!(parse_google(&json!([[], null, "ja"])).is_none());
    }

    #[test]
    fn parses_mymemory_answer() {
        let v = json!({"responseData": {"translatedText": "Good morning"}});
        assert_eq!(parse_mymemory(&v).as_deref(), Some("Good morning"));
        let q = json!({"responseData": {"translatedText": "MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS"}});
        assert!(parse_mymemory(&q).is_none());
    }

    #[test]
    fn url_encoding_is_utf8() {
        assert_eq!(encode("あ b"), "%E3%81%82%20b");
    }
}
