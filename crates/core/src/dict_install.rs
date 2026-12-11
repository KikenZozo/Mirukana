//! One-click dictionary installation. **Basic feature, never gated.**
//!
//! Nothing is bundled and nothing is requested at launch: the user presses "Télécharger"
//! (explicit action, C1). The dictionary is a *versioned asset hosted by the project* (a small
//! `manifest.json` + the JMdict data converted by `scripts/build_dictionary_release.py` to the
//! `jmdict-simplified` JSON layout, with the pitch accent of each reading added), verified by SHA-256, converted once into the local
//! index (documents in the `dict_entries` / `dict_terms` / `dict_meta` collections of the application storage, used by
//! [`crate::dictionary`]), and works offline afterwards.
//! Updates are *offered* when the user checks (button), never forced.

use immersion_platform::{HttpClient, HttpOptions, PlatformError, StorageBackend};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::dictionary::StoredEntry;

pub const ATTRIBUTION: &str = "Données issues de JMdict, © Electronic Dictionary Research and Development Group, licence CC BY-SA 4.0 (https://www.edrdg.org/edrdg/licence.html). \
Accents de hauteur : Kanjium (https://github.com/mifunetoshiro/kanjium), licence CC BY-SA 4.0, compilés d'après le dictionnaire d'accents NHK et d'autres sources.";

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
    /// The data carries the pitch accent of the readings.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pitch: bool,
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
    /// Layout of the stored data ([`crate::dictionary::FORMAT`]); an installation from before it was recorded is format 1
    /// and has to be downloaded again.
    #[serde(default = "one")]
    pub format: u32,
    /// The installed data has pitch accents.
    #[serde(default)]
    pub pitch: bool,
}

fn one() -> u32 {
    1
}

/// True when `manifest` is a different (newer) version than the installed one.
/// The installed dictionary, if any.
pub async fn installed(db: &dyn StorageBackend) -> Option<InstalledDict> {
    let meta = db.get("dict_meta", "info").await.ok().flatten()?;
    serde_json::from_value(meta).ok()
}

pub fn update_available(installed: &InstalledDict, manifest: &DictManifest) -> bool {
    // an installation in an older layout is always offered the download again
    installed.format < crate::dictionary::FORMAT
        || (manifest.pitch && !installed.pitch)
        || (installed.version != manifest.version && manifest.version > installed.version)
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

/// One parsed entry waiting to be written: its document (compact JSON, parsed only when shown) and the terms that find it.
struct Row {
    id: u64,
    json: String,
    terms: Vec<(String, u8)>,
    langs: Vec<String>,
    pitch: bool,
}

fn row_of(w: &serde_json::Value) -> Option<Row> {
    let (id, e) = StoredEntry::from_word(w)?;
    let mut langs: Vec<String> = Vec::new();
    for l in e.languages() {
        if !langs.iter().any(|x| x == l) {
            langs.push(l.to_string());
        }
    }
    Some(Row { id, terms: e.ranked_terms(), pitch: e.r.iter().any(|r| !r.p.is_empty()), json: serde_json::to_string(&e).ok()?, langs })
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

/// Most entries kept for one term (a few kana forms have hundreds of homophones; nobody reads past the first dozen).
const MAX_IDS_PER_TERM: usize = 30;

/// `jmdict-simplified` JSON (parsed as a stream) → the dictionary collections in `target`: one document per entry and, for
/// every written form and reading, the list of entries that have it, best first (common before rare, primary form before
/// the others, then by id). Words without pitch accent or tags (a plain JMdict file) import fine; they just show none.
pub async fn import_jmdict<R: std::io::Read>(reader: R, target: &dyn StorageBackend, version: &str, license: &str) -> Result<InstalledDict, DictError> {
    let mut rows: Vec<Row> = Vec::new();
    let mut saw_words = false;
    let mut de = serde_json::Deserializer::from_reader(std::io::BufReader::new(reader));
    serde::Deserializer::deserialize_map(&mut de, TopVisitor(&mut rows, &mut saw_words)).map_err(|e| DictError::Data(e.to_string()))?;
    if !saw_words {
        return Err(DictError::Data("no `words` array (not a jmdict-simplified file)".into()));
    }
    let mut by_term: std::collections::HashMap<String, Vec<(u8, u64)>> = std::collections::HashMap::new();
    for r in &rows {
        for (t, score) in &r.terms {
            by_term.entry(t.clone()).or_default().push((*score, r.id));
        }
    }
    let mut terms: Vec<(String, serde_json::Value)> = by_term
        .into_iter()
        .map(|(t, mut v)| {
            v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            v.dedup_by_key(|x| x.1);
            v.truncate(MAX_IDS_PER_TERM);
            let ids = v.iter().map(|x| x.1.to_string()).collect::<Vec<_>>().join(",");
            (t, serde_json::Value::String(ids))
        })
        .collect();
    terms.sort_by(|a, b| a.0.cmp(&b.0));
    let languages: Vec<String> = rows.iter().flat_map(|r| r.langs.iter().cloned()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let pitch = rows.iter().any(|r| r.pitch);
    let count = rows.len();
    let entries: Vec<(String, serde_json::Value)> = rows.into_iter().map(|r| (r.id.to_string(), serde_json::Value::String(r.json))).collect();
    let info = InstalledDict { version: version.to_string(), license: license.to_string(), entries: count, languages, format: crate::dictionary::FORMAT, pitch };
    // parsing succeeded: only now replace the previous dictionary
    target.delete_prefix("dict_meta", "").await.map_err(db)?;
    target.delete_prefix("dict_terms", "").await.map_err(db)?;
    target.delete_prefix("dict_entries", "").await.map_err(db)?;
    target.put_many("dict_entries", &entries).await.map_err(db)?;
    target.put_many("dict_terms", &terms).await.map_err(db)?;
    target.put("dict_meta", "info", &serde_json::to_value(&info).unwrap_or_default()).await.map_err(db)?;
    Ok(info)
}
