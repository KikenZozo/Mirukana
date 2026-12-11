//! The imported / installed dictionary: a read-only database (`jmdict_terms`, `jmdict_entries`) opened through
//! a [`StorageBackend`] of its own. The application ships **no** dictionary data. Without a database the feature
//! reports `not installed` and everything else keeps working.
//!
//! Glosses are stored per language and the language shown is chosen at lookup time ([`Dictionary::with_languages`]),
//! sense by sense: the first preferred language that has a gloss for that sense, then English, then any other language.
//! JMdict is far more complete in English than in the other languages, so a sense that has no French gloss still shows
//! its English one rather than disappearing.

use std::sync::Arc;

use immersion_platform::StorageBackend;

use crate::lexicon::{DictEntry, Lexicon, LexiconError};

/// Language every JMdict sense has, and the last resort of the preference order.
pub const FALLBACK_LANG: &str = "eng";
const MAX_GLOSSES: usize = 6;

/// A list of display languages as the user gave it: JMdict codes (three letters), lower-case, no duplicate, at most
/// [`MAX_LANGS`]. Anything else is an error rather than being silently dropped.
pub fn normalize_langs(langs: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for l in langs {
        let l = l.trim().to_ascii_lowercase();
        if l.len() != 3 || !l.bytes().all(|b| b.is_ascii_lowercase()) {
            return Err(format!("`{l}` is not a language code (expected three letters, e.g. `eng`, `fre`)"));
        }
        if !out.contains(&l) {
            out.push(l);
        }
    }
    if out.is_empty() {
        return Err("choose at least one language".into());
    }
    if out.len() > MAX_LANGS {
        return Err(format!("at most {MAX_LANGS} languages"));
    }
    Ok(out)
}
pub const MAX_LANGS: usize = 5;

pub struct Dictionary {
    db: Arc<dyn StorageBackend>,
    langs: Vec<String>,
}

impl Dictionary {
    /// `Ok(None)` when no dictionary is installed in `db` (no `dict_meta` document). English is shown until
    /// [`with_languages`](Self::with_languages) says otherwise.
    pub async fn open(db: Arc<dyn StorageBackend>) -> Result<Option<Dictionary>, LexiconError> {
        let meta = db.get("dict_meta", "info").await.map_err(|e| LexiconError(e.to_string()))?;
        Ok(meta.map(|_| Dictionary { db, langs: vec![FALLBACK_LANG.into()] }))
    }

    /// Display languages in order of preference (JMdict codes: `fre`, `ger`…). Empty keeps English.
    pub fn with_languages(mut self, langs: &[String]) -> Self {
        if !langs.is_empty() {
            self.langs = langs.to_vec();
        }
        self
    }

    /// Glosses of the senses stored in `json`, and the languages they came in. Reads the current layout
    /// (`{"l":{"eng":[…]}}`) and the earlier English-only one (`{"glosses":[…]}`).
    fn glosses(&self, json: &str) -> (Vec<String>, Vec<String>) {
        glosses_in(&self.langs, json)
    }

    /// Longest dictionary word starting at character `char_idx` (see [`Lexicon::lookup_at`]).
    pub async fn lookup_at(&self, text: &str, char_idx: usize) -> Result<Option<DictEntry>, LexiconError> {
        Lexicon::lookup_at(self, text, char_idx).await
    }
}

/// Glosses of the senses stored in `json` for the display languages `langs`, and the languages they came in.
/// Reads the current layout (`{"l":{"eng":[…]}}`) and the earlier English-only one (`{"glosses":[…]}`).
pub fn glosses_in(langs: &[String], json: &str) -> (Vec<String>, Vec<String>) {
    let Ok(serde_json::Value::Array(senses)) = serde_json::from_str::<serde_json::Value>(json) else { return Default::default() };
    let mut out: Vec<String> = Vec::new();
    let mut used: Vec<String> = Vec::new();
    for sense in &senses {
        let Some((lang, glosses)) = pick(langs, sense) else { continue };
        if !used.contains(&lang) {
            used.push(lang);
        }
        out.extend(glosses);
    }
    out.truncate(MAX_GLOSSES);
    (out, used)
}

fn pick(langs: &[String], sense: &serde_json::Value) -> Option<(String, Vec<String>)> {
    let texts = |v: &serde_json::Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|g| g.as_str().map(String::from)).collect() };
    if let Some(by_lang) = sense["l"].as_object() {
        let wanted = langs.iter().map(String::as_str).chain([FALLBACK_LANG]);
        for l in wanted {
            let g = by_lang.get(l).map(texts).unwrap_or_default();
            if !g.is_empty() {
                return Some((l.to_string(), g));
            }
        }
        // no preferred language and no English: whatever the sense has, in a stable order
        let mut keys: Vec<&String> = by_lang.keys().collect();
        keys.sort();
        return keys.into_iter().map(|k| (k.clone(), texts(&by_lang[k]))).find(|(_, g)| !g.is_empty());
    }
    let g = texts(&sense["glosses"]);
    (!g.is_empty()).then(|| (FALLBACK_LANG.to_string(), g))
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Lexicon for Dictionary {
    /// One document per term, holding the best entry for it (common first, then primary form), computed at install time.
    async fn lookup_exact(&self, term: &str) -> Result<Option<DictEntry>, LexiconError> {
        let doc = self.db.get("dict_terms", term).await.map_err(|e| LexiconError(e.to_string()))?;
        Ok(doc.map(|d| {
            let (glosses, langs) = self.glosses(d["s"].as_str().unwrap_or("[]"));
            DictEntry {
                expression: d["e"].as_str().unwrap_or("").into(),
                reading: d["r"].as_str().unwrap_or("").into(),
                is_common: d["c"].as_bool().unwrap_or(false),
                pos: d["p"].as_str().unwrap_or("").into(),
                glosses,
                langs,
                matched: term.to_string(),
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dict(langs: &[&str]) -> Vec<String> {
        langs.iter().map(|s| s.to_string()).collect()
    }
    fn gl(langs: &[&str], json: &str) -> (Vec<String>, Vec<String>) {
        glosses_in(&dict(langs), json)
    }

    fn senses() -> String {
        json!([{ "l": { "eng": ["school"], "fre": ["école"] } }, { "l": { "eng": ["educational institution"] } }]).to_string()
    }

    #[test]
    fn the_preferred_language_wins_sense_by_sense_with_english_as_fallback() {
        let (g, langs) = gl(&["fre"], &senses());
        assert_eq!(g, vec!["école", "educational institution"], "the second sense has no French gloss: it falls back to English");
        assert_eq!(langs, vec!["fre", "eng"]);
        let (g, langs) = gl(&["eng"], &senses());
        assert_eq!(g, vec!["school", "educational institution"]);
        assert_eq!(langs, vec!["eng"]);
    }

    #[test]
    fn preferences_are_tried_in_order() {
        let sense = json!([{ "l": { "eng": ["a"], "ger": ["b"], "rus": ["c"] } }]).to_string();
        assert_eq!(gl(&["spa", "rus", "ger"], &sense).0, vec!["c"]);
        assert_eq!(gl(&["spa"], &sense).0, vec!["a"], "no preferred language: English");
    }

    #[test]
    fn a_sense_without_english_or_preference_still_shows_something() {
        let sense = json!([{ "l": { "hun": ["x"], "ger": ["y"] } }]).to_string();
        assert_eq!(gl(&["fre"], &sense), (vec!["y".to_string()], vec!["ger".to_string()]));
    }

    #[test]
    fn a_dictionary_installed_before_languages_were_kept_reads_as_english() {
        let old = json!([{ "glosses": ["school", "college"] }]).to_string();
        assert_eq!(gl(&["fre"], &old), (vec!["school".to_string(), "college".to_string()], vec!["eng".to_string()]));
    }

    #[test]
    fn at_most_six_glosses_and_garbage_is_empty() {
        let many = json!([{ "l": { "eng": ["1","2","3","4","5"] } }, { "l": { "eng": ["6","7","8"] } }]).to_string();
        assert_eq!(gl(&["eng"], &many).0.len(), 6);
        assert_eq!(gl(&["eng"], "not json"), (vec![], vec![]));
    }

    #[test]
    fn language_codes_are_validated() {
        assert_eq!(normalize_langs(&[" FRE ".into(), "eng".into(), "fre".into()]).unwrap(), vec!["fre", "eng"]);
        assert!(normalize_langs(&[]).is_err());
        assert!(normalize_langs(&["fr".into()]).is_err());
        assert!(normalize_langs(&["f-e".into()]).is_err());
        assert!(normalize_langs(&["aaa", "bbb", "ccc", "ddd", "eee", "fff"].map(String::from)).is_err());
    }
}
