//! One-click dictionary installation. **Basic feature, never gated.**
//!
//! Nothing is bundled and nothing is requested at launch: the user presses "Télécharger"
//! (explicit action, C1). The dictionary is a *versioned asset hosted by the project* (a small
//! `manifest.json` + the JMdict data converted by `scripts/build_dictionary_release.py` to the
//! `jmdict-simplified` JSON layout), verified by SHA-256, converted once into the local index
//! (documents in the `dict_terms` / `dict_meta` collections of the application storage, used by [`crate::dictionary`]), and works offline afterwards.
//! Updates are *offered* when the user checks (button), never forced.

use immersion_platform::{HttpClient, HttpOptions, PlatformError, StorageBackend};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub const ATTRIBUTION: &str =
    "Données issues de JMdict, © Electronic Dictionary Research and Development Group, licence CC BY-SA 4.0 (https://www.edrdg.org/edrdg/licence.html).";

/// Where the project publishes the dictionary asset (a GitHub Release of this repository).
/// Override with `IMMERSION_DICT_MANIFEST_URL` (development / mirrors).
pub const DEFAULT_MANIFEST_URL: &str = "https://github.com/KikenZozo/mirukana/releases/download/dictionary/manifest.json";

const MAX_BYTES: u64 = 300 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum DictError {
    #[error("network error: {0}")]
    Network(String),
    #[error("the dictionary manifest is invalid: {0}")]
    Manifest(String),
    #[error("integrity check failed (expected {expected}, got {got}): nothing was installed")]
    Checksum { expected: String, got: String },
    #[error("the dictionary data is not valid: {0}")]
    Data(String),
    #[error("disk error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictManifest {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub license: String,
    #[serde(default)]
    pub languages: Vec<String>,
    /// `"gzip"` when the asset is a gzip-compressed JSON (the SHA-256 is of the downloaded bytes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledDict {
    pub version: String,
    pub license: String,
    pub entries: usize,
    /// Gloss languages present in the installed data (JMdict codes: `eng`, `fre`, `ger`…). Empty for a dictionary
    /// installed before several languages were kept: it holds English only.
    #[serde(default)]
    pub languages: Vec<String>,
}

/// True when `manifest` is a different (newer) version than the installed one.
/// The installed dictionary, if any.
pub async fn installed(db: &dyn StorageBackend) -> Option<InstalledDict> {
    let meta = db.get("dict_meta", "info").await.ok().flatten()?;
    serde_json::from_value(meta).ok()
}

pub fn update_available(installed: &InstalledDict, manifest: &DictManifest) -> bool {
    (installed.version != manifest.version && manifest.version > installed.version)
        // same version, but the published data has languages this installation lacks (offered, never forced)
        || manifest.languages.iter().any(|l| !installed.has_language(l))
}

impl InstalledDict {
    /// An installation from before several languages were kept (`languages` empty) holds English only.
    pub fn has_language(&self, lang: &str) -> bool {
        if self.languages.is_empty() { lang == "eng" } else { self.languages.iter().any(|l| l == lang) }
    }
}

fn check_url(u: &str) -> Result<(), DictError> {
    let url = url::Url::parse(u).map_err(|e| DictError::Manifest(format!("invalid URL `{u}`: {e}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(DictError::Manifest("only http(s) URLs are allowed".into()));
    }
    Ok(())
}

pub async fn fetch_manifest(http: &dyn HttpClient, url: &str) -> Result<DictManifest, DictError> {
    check_url(url)?;
    let resp = http.get(url, &HttpOptions::default().timeout(20_000).max_bytes(1024 * 1024)).await.map_err(|e| DictError::Network(e.to_string()))?;
    if !resp.is_success() {
        return Err(DictError::Network(format!("{url} answered HTTP {}", resp.status)));
    }
    let m: DictManifest = serde_json::from_slice(&resp.body).map_err(|e| DictError::Manifest(e.to_string()))?;
    check_url(&m.url)?;
    if m.sha256.len() != 64 || !m.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(DictError::Manifest("sha256 must be 64 hex characters".into()));
    }
    if m.size_bytes == 0 || m.size_bytes > MAX_BYTES {
        return Err(DictError::Manifest("unreasonable size".into()));
    }
    Ok(m)
}

/// Downloads, verifies (SHA-256 of the downloaded bytes) and converts the dictionary into `target`, the
/// application storage. Everything that can fail (download, checksum, parsing) happens **before** the previous
/// dictionary is replaced, so a failed install leaves it untouched.
pub async fn install_into(http: &dyn HttpClient, m: &DictManifest, target: &dyn StorageBackend) -> Result<InstalledDict, DictError> {
    check_url(&m.url)?;
    let resp = http.get(&m.url, &HttpOptions::default().timeout(600_000).max_bytes(MAX_BYTES)).await.map_err(|e| match e {
        PlatformError::TooLarge(_) => DictError::Data("download too large".into()),
        other => DictError::Network(other.to_string()),
    })?;
    if !resp.is_success() {
        return Err(DictError::Network(format!("download answered HTTP {}", resp.status)));
    }
    let bytes = resp.body;
    let got = hex(&Sha256::digest(&bytes));
    if !got.eq_ignore_ascii_case(&m.sha256) {
        return Err(DictError::Checksum { expected: m.sha256.clone(), got });
    }
    match m.compression.as_deref() {
        Some("gzip") => import_jmdict(flate2::read::GzDecoder::new(&bytes[..]), target, &m.version, &m.license).await,
        None | Some("none") => import_jmdict(&bytes[..], target, &m.version, &m.license).await,
        Some(other) => Err(DictError::Manifest(format!("unsupported compression `{other}`"))),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// One parsed entry waiting to be written.
struct Row {
    headword: String,
    reading: String,
    common: bool,
    pos: String,
    senses: String,
    terms: Vec<String>,
    /// Languages of the glosses of this entry.
    langs: Vec<String>,
}

fn row_of(w: &serde_json::Value) -> Option<Row> {
    let kanji: Vec<&str> = w["kanji"].as_array().into_iter().flatten().filter_map(|k| k["text"].as_str()).collect();
    let kana: Vec<&str> = w["kana"].as_array().into_iter().flatten().filter_map(|k| k["text"].as_str()).collect();
    let reading = *kana.first()?;
    let headword = kanji.first().copied().unwrap_or(reading);
    let common = w["kanji"].as_array().into_iter().chain(w["kana"].as_array()).flatten().any(|x| x["common"] == true);
    // one object per sense, glosses kept **per language** (`{"l":{"eng":[…],"fre":[…]}}`): the language shown is chosen at
    // lookup time, so changing it never needs a re-install. A gloss without `lang` is English (the jmdict-simplified default).
    let mut langs: Vec<String> = Vec::new();
    let senses: Vec<serde_json::Value> = w["sense"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            let mut by_lang: std::collections::BTreeMap<&str, Vec<&str>> = std::collections::BTreeMap::new();
            for g in s["gloss"].as_array().into_iter().flatten() {
                if let Some(text) = g["text"].as_str() {
                    by_lang.entry(g["lang"].as_str().unwrap_or("eng")).or_default().push(text);
                }
            }
            for l in by_lang.keys() {
                if !langs.iter().any(|x| x == l) {
                    langs.push((*l).to_string());
                }
            }
            serde_json::json!({ "l": by_lang })
        })
        .collect();
    let pos = w["sense"][0]["partOfSpeech"].as_array().map(|p| p.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(",")).unwrap_or_default();
    let mut terms: Vec<String> = kanji.iter().chain(kana.iter()).map(|t| t.to_string()).collect();
    terms.dedup();
    Some(Row { headword: headword.to_string(), reading: reading.to_string(), common, pos, senses: serde_json::Value::Array(senses).to_string(), terms, langs })
}

struct WordsVisitor<'a>(&'a mut Vec<Row>);
impl<'de> serde::de::Visitor<'de> for WordsVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an array of jmdict-simplified words")
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        // each word is parsed, reduced to a compact row and dropped: the 120 MB JSON is never held in memory
        while let Some(w) = seq.next_element::<serde_json::Value>()? {
            if let Some(row) = row_of(&w) {
                self.0.push(row);
            }
        }
        Ok(())
    }
}
struct WordsSeed<'a>(&'a mut Vec<Row>);
impl<'de> serde::de::DeserializeSeed<'de> for WordsSeed<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(WordsVisitor(self.0))
    }
}
struct TopVisitor<'a>(&'a mut Vec<Row>, &'a mut bool);
impl<'de> serde::de::Visitor<'de> for TopVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a jmdict-simplified object")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            if key == "words" {
                *self.1 = true;
                map.next_value_seed(WordsSeed(self.0))?;
            } else {
                map.next_value::<serde::de::IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

fn db(e: PlatformError) -> DictError {
    DictError::Io(e.to_string())
}

/// `jmdict-simplified` JSON (parsed as a stream) → the dictionary collections in `target`. The JSON is reduced to one
/// document per term (the best entry for that term: common first, then primary form), which makes lookups a single `get`.
pub async fn import_jmdict<R: std::io::Read>(reader: R, target: &dyn StorageBackend, version: &str, license: &str) -> Result<InstalledDict, DictError> {
    let mut rows: Vec<Row> = Vec::new();
    let mut saw_words = false;
    let mut de = serde_json::Deserializer::from_reader(std::io::BufReader::new(reader));
    serde::Deserializer::deserialize_map(&mut de, TopVisitor(&mut rows, &mut saw_words)).map_err(|e| DictError::Data(e.to_string()))?;
    if !saw_words {
        return Err(DictError::Data("no `words` array (not a jmdict-simplified file)".into()));
    }
    // best entry per term
    let mut best: std::collections::HashMap<&str, (u8, usize)> = std::collections::HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        for t in &r.terms {
            let score = u8::from(r.common) * 2 + u8::from(*t == r.headword);
            let e = best.entry(t.as_str()).or_insert((score, i));
            if score > e.0 {
                *e = (score, i);
            }
        }
    }
    let mut items: Vec<(String, serde_json::Value)> = Vec::with_capacity(best.len());
    for (term, (_, i)) in best {
        let r = &rows[i];
        items.push((term.to_string(), serde_json::json!({ "e": r.headword, "r": r.reading, "c": r.common, "p": r.pos, "s": r.senses })));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let languages: Vec<String> = rows.iter().flat_map(|r| r.langs.iter().cloned()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let info = InstalledDict { version: version.to_string(), license: license.to_string(), entries: rows.len(), languages };
    // parsing succeeded: only now replace the previous dictionary
    target.delete_prefix("dict_meta", "").await.map_err(db)?;
    target.delete_prefix("dict_terms", "").await.map_err(db)?;
    target.put_many("dict_terms", &items).await.map_err(db)?;
    target.put("dict_meta", "info", &serde_json::to_value(&info).unwrap_or_default()).await.map_err(db)?;
    Ok(info)
}
