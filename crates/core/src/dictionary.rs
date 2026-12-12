//! The imported / installed dictionary and the lookup engine on top of it. The application ships **no** dictionary data.
//! Without a database the feature reports `not installed` and everything else keeps working.
//!
//! # Storage (format 2)
//!
//! * `dict_entries` — one document per JMdict entry, key = the entry id, value = the entry as a compact JSON **string**
//!   ([`StoredEntry`]: written forms, readings with their pitch accent, senses with their tags and their glosses in every
//!   language). A string keeps the memory of a 200 000-entry import low and is parsed only when an entry is shown.
//! * `dict_terms` — one document per written form (kanji or kana), key = the form, value = the ids of the entries that have
//!   it, best first (`"1,2,3"`).
//! * `dict_meta/info` — [`crate::dict_install::InstalledDict`].
//!
//! # Lookup
//!
//! [`Dictionary::lookup`] does what the popup dictionaries do, and a bit more: the sentence around the clicked character
//! is **segmented** (dynamic programming over every dictionary word and every deinflected form that fits, preferring long
//! and common words), and the clicked character gets the word that *contains* it. So clicking 幹 of 新幹線 shows 新幹線,
//! not 幹 and not 新, and clicking the 込 of 食べ込んでいた shows the whole inflected verb with its dictionary form.
//! Inflections are undone by [`crate::deinflect`] and checked against the entry's part of speech.
//!
//! Glosses are stored per language and the language shown is chosen at lookup time ([`Dictionary::with_languages`]),
//! sense by sense: the first preferred language that has a gloss for that sense, then English, then any other language.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use immersion_platform::StorageBackend;
use serde::{Deserialize, Serialize};

use crate::deinflect::{self, pos_bits};
use crate::lexicon::{DictEntry, Lexicon, LexiconError};

/// Language every JMdict sense has, and the last resort of the preference order.
pub const FALLBACK_LANG: &str = "eng";
/// Version of the storage layout written by this code.
pub const FORMAT: u32 = 2;
const MAX_SPAN: usize = 14;
/// The particles and copula forms that hold a sentence together: the segmenter gives them a head start over rare words made of the same kana.
const FUNCTION_WORDS: &[&str] = &[
    "は", "が", "を", "に", "へ", "で", "と", "も", "の", "や", "か", "ね", "よ", "ぞ", "ぜ", "わ", "さ", "な", "だ", "です", "から", "まで", "より", "けど", "でも", "ので", "のに", "って", "しか", "だけ", "ばかり", "など", "とか",
];
const MAX_ENTRIES: usize = 10;
const MAX_ALTERNATIVES: usize = 8;
/// Characters examined on each side of the click.
const WINDOW_BEFORE: usize = 24;
const WINDOW_AFTER: usize = 40;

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

// ------------------------------------------------------------------------------------------------ stored model

fn is_false(b: &bool) -> bool {
    !*b
}

/// A written form (kanji) or a reading (kana) of an entry. Short names: this is stored 400 000 times.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Form {
    /// The text.
    pub t: String,
    /// Common (JMdict `news1`, `ichi1`, `spec1`, `gai1`…).
    #[serde(default, skip_serializing_if = "is_false")]
    pub c: bool,
    /// JMdict tags of this form: `rK` (rarely used kanji), `ik` (irregular kana), `ateji`…
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub g: Vec<String>,
    /// Readings only: the kanji forms this reading goes with (empty: all of them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub a: Vec<String>,
    /// Readings only: pitch accent patterns, as the mora after which the pitch falls (0 = flat, 1 = drops after the first mora).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub p: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sense {
    /// Parts of speech (`n`, `v1`, `adj-i`…).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub p: Vec<String>,
    /// Fields of application (`comp`, `med`…).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub f: Vec<String>,
    /// Misc tags (`uk` usually kana, `col`, `sl`, `arch`…) and dialects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub m: Vec<String>,
    /// Free notes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub i: Vec<String>,
    /// Written forms this sense is restricted to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ak: Vec<String>,
    /// Readings this sense is restricted to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ar: Vec<String>,
    /// Glosses by language.
    #[serde(default)]
    pub l: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StoredEntry {
    #[serde(default)]
    pub k: Vec<Form>,
    #[serde(default)]
    pub r: Vec<Form>,
    #[serde(default)]
    pub s: Vec<Sense>,
}

fn strings(v: &serde_json::Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
}

impl StoredEntry {
    /// From a word of the `jmdict-simplified` layout (the application's own asset adds `pitch` to the kana). `None` for
    /// a word without a reading.
    pub fn from_word(w: &serde_json::Value) -> Option<(u64, StoredEntry)> {
        let id = match &w["id"] {
            serde_json::Value::String(s) => s.parse().ok()?,
            v => v.as_u64()?,
        };
        let k: Vec<Form> = w["kanji"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| Some(Form { t: x["text"].as_str()?.to_string(), c: x["common"] == true, g: strings(&x["tags"]), ..Default::default() }))
            .collect();
        let r: Vec<Form> = w["kana"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| {
                let a = strings(&x["appliesToKanji"]);
                let a = if a.iter().any(|s| s == "*") { Vec::new() } else { a };
                let p = x["pitch"].as_array().into_iter().flatten().filter_map(|n| n.as_u64().and_then(|n| u8::try_from(n).ok())).collect();
                Some(Form { t: x["text"].as_str()?.to_string(), c: x["common"] == true, g: strings(&x["tags"]), a, p })
            })
            .collect();
        if r.is_empty() {
            return None;
        }
        let s: Vec<Sense> = w["sense"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| {
                let restrict = |v: &serde_json::Value| {
                    let l = strings(v);
                    if l.iter().any(|s| s == "*") { Vec::new() } else { l }
                };
                let mut m = strings(&x["misc"]);
                m.extend(strings(&x["dialect"]));
                let mut l: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for g in x["gloss"].as_array().into_iter().flatten() {
                    if let Some(text) = g["text"].as_str() {
                        l.entry(g["lang"].as_str().unwrap_or("eng").to_string()).or_default().push(text.to_string());
                    }
                }
                Sense { p: strings(&x["partOfSpeech"]), f: strings(&x["field"]), m, i: strings(&x["info"]), ak: restrict(&x["appliesToKanji"]), ar: restrict(&x["appliesToKana"]), l }
            })
            .collect();
        Some((id, StoredEntry { k, r, s }))
    }

    /// Kinds of word this entry is, for checking a deinflected form against it.
    pub fn kinds(&self) -> u32 {
        pos_bits(self.s.iter().flat_map(|s| s.p.iter().map(String::as_str)))
    }

    pub fn is_common(&self) -> bool {
        self.k.iter().chain(&self.r).any(|f| f.c)
    }

    /// Gloss languages of this entry.
    pub fn languages(&self) -> impl Iterator<Item = &str> {
        self.s.iter().flat_map(|s| s.l.keys().map(String::as_str))
    }

    /// Terms (written forms and readings) that find this entry, each with its rank for that term (higher = better):
    /// a common form beats a rare one, the primary form beats the others, a reading that is how the word is usually
    /// written (`uk`) is primary, and rarely-used / irregular forms are demoted.
    pub fn ranked_terms(&self) -> Vec<(String, u8)> {
        let entry_common = u8::from(self.is_common());
        let usually_kana = self.s.iter().any(|s| s.m.iter().any(|m| m == "uk"));
        let demoted = |f: &Form| f.g.iter().any(|g| matches!(g.as_str(), "rK" | "oK" | "iK" | "sK" | "ik" | "ok" | "sk" | "io"));
        let mut out: Vec<(String, u8)> = Vec::new();
        let mut push = |t: &str, score: u8| {
            if let Some(e) = out.iter_mut().find(|(x, _)| x == t) {
                e.1 = e.1.max(score);
            } else {
                out.push((t.to_string(), score));
            }
        };
        for (i, f) in self.k.iter().enumerate() {
            let s = (u8::from(f.c) * 4 + u8::from(i == 0 && !usually_kana) * 2 + entry_common).saturating_sub(if demoted(f) { 3 } else { 0 });
            push(&f.t, s);
        }
        for (i, f) in self.r.iter().enumerate() {
            let primary = self.k.is_empty() || usually_kana;
            let s = (u8::from(f.c) * 4 + u8::from(primary && i == 0) * 2 + entry_common).saturating_sub(if demoted(f) { 3 } else { 0 });
            push(&f.t, s);
        }
        out
    }
}

// ------------------------------------------------------------------------------------------------ results

/// A span of the text, in characters (end exclusive).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub surface: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SenseView {
    pub pos: Vec<String>,
    pub field: Vec<String>,
    pub misc: Vec<String>,
    pub info: Vec<String>,
    pub glosses: Vec<String>,
    /// Language the glosses are in.
    pub lang: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pitch {
    pub reading: String,
    /// Each pattern is the number of the mora after which the pitch falls (0: it does not).
    pub downsteps: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OtherForm {
    pub text: String,
    /// `"kanji"` or `"kana"`.
    pub kind: &'static str,
    pub common: bool,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EntryView {
    pub id: u64,
    /// The written form that matched (the dictionary form: `食べる`, not `食べた`).
    pub expression: String,
    /// The usual headword of the entry (first written form, or the reading of a kana-only word).
    pub headword: String,
    pub reading: String,
    /// Every reading that goes with `expression`, with its pitch accent.
    pub readings: Vec<Reading>,
    pub common: bool,
    /// Tags of the matched form (`rK`…).
    pub tags: Vec<String>,
    pub pitch: Vec<Pitch>,
    pub senses: Vec<SenseView>,
    pub forms: Vec<OtherForm>,
    /// Inflections that were undone to reach `expression`, from the dictionary form outwards (empty: not inflected).
    pub deinflection: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reading {
    pub text: String,
    pub common: bool,
    pub downsteps: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Lookup {
    /// The word under the click (characters), if there is one.
    pub token: Option<Span>,
    pub entries: Vec<EntryView>,
    /// Other words that contain the clicked character (longer or shorter), to pick another reading of the text.
    pub alternatives: Vec<Span>,
}

/// A piece of a segmented sentence.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub span: Span,
    /// Best entry for it, if the segment is a dictionary word.
    pub entry: Option<EntryView>,
}

// ------------------------------------------------------------------------------------------------ engine

fn is_word_char(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}' | 'ー' | '々' | '〆' | '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}')
        || c.is_ascii_alphanumeric()
}

fn is_kana(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}' | 'ー')
}

/// The entries one reading of a span leads to: the span as it is, or one dictionary form it can be an inflection of.
struct Group {
    term: String,
    labels: Vec<&'static str>,
    ids: Vec<u64>,
    common: bool,
    /// Every sense of the best entry is an interjection or an expression (こんにちは, ありがとう, 気がいい).
    idiom: bool,
    /// The best entry is nothing but a plain noun.
    plain_noun: bool,
    /// A particle or the copula: the words a sentence is held together with.
    function: bool,
    /// Some form of the best entry is common.
    entry_common: bool,
    /// Length of the usual reading, in kana: of two readings of one spelling (行く, 行う), the shorter is the more frequent.
    reading_len: usize,
}

struct Hit {
    len: usize,
    /// Best first.
    groups: Vec<Group>,
}

#[derive(Default)]
struct Cache {
    terms: HashMap<String, Option<Vec<u64>>>,
    entries: HashMap<u64, Option<Arc<StoredEntry>>>,
}

pub struct Dictionary {
    db: Arc<dyn StorageBackend>,
    langs: Vec<String>,
    format: u32,
}

fn lexerr(e: impl ToString) -> LexiconError {
    LexiconError(e.to_string())
}

impl Dictionary {
    /// `Ok(None)` when no dictionary is installed in `db` (no `dict_meta` document). English is shown until
    /// [`with_languages`](Self::with_languages) says otherwise.
    pub async fn open(db: Arc<dyn StorageBackend>) -> Result<Option<Dictionary>, LexiconError> {
        let meta = db.get("dict_meta", "info").await.map_err(lexerr)?;
        Ok(meta.map(|m| Dictionary { db, langs: vec![FALLBACK_LANG.into()], format: m["format"].as_u64().unwrap_or(1) as u32 }))
    }

    /// False for a dictionary installed by an older version of the application: its data has no senses grouped by
    /// part of speech, no pitch accent and one entry per word. It has to be downloaded again.
    pub fn is_current(&self) -> bool {
        self.format >= FORMAT
    }

    /// Display languages in order of preference (JMdict codes: `fre`, `ger`…). Empty keeps English.
    pub fn with_languages(mut self, langs: &[String]) -> Self {
        if !langs.is_empty() {
            self.langs = langs.to_vec();
        }
        self
    }

    async fn term_ids(&self, cache: &mut Cache, term: &str) -> Result<Option<Vec<u64>>, LexiconError> {
        if let Some(v) = cache.terms.get(term) {
            return Ok(v.clone());
        }
        let ids = self.db.get("dict_terms", term).await.map_err(lexerr)?.and_then(|d| d.as_str().map(|s| s.split(',').filter_map(|x| x.parse().ok()).collect::<Vec<u64>>())).filter(|v| !v.is_empty());
        cache.terms.insert(term.to_string(), ids.clone());
        Ok(ids)
    }

    async fn entry(&self, cache: &mut Cache, id: u64) -> Result<Option<Arc<StoredEntry>>, LexiconError> {
        if let Some(v) = cache.entries.get(&id) {
            return Ok(v.clone());
        }
        let e = self
            .db
            .get("dict_entries", &id.to_string())
            .await
            .map_err(lexerr)?
            .and_then(|d| d.as_str().and_then(|s| serde_json::from_str::<StoredEntry>(s).ok()))
            .map(Arc::new);
        cache.entries.insert(id, e.clone());
        Ok(e)
    }

    /// Every word that starts at `chars[i]`, one [`Hit`] per length.
    async fn hits_at(&self, cache: &mut Cache, chars: &[char], i: usize) -> Result<Vec<Hit>, LexiconError> {
        let mut out = Vec::new();
        let max = (chars.len() - i).min(MAX_SPAN);
        for len in 1..=max {
            if !is_word_char(chars[i + len - 1]) {
                break;
            }
            let surface: String = chars[i..i + len].iter().collect();
            let mut groups: Vec<Group> = Vec::new();
            for c in deinflect::deinflect(&surface) {
                if !c.is_lookup() {
                    continue;
                }
                let Some(mut ids) = self.term_ids(cache, &c.term).await? else { continue };
                if c.is_inflected() {
                    let mut ok = Vec::new();
                    for id in ids {
                        if let Some(e) = self.entry(cache, id).await? {
                            if c.accepts(e.kinds()) {
                                ok.push(id);
                            }
                        }
                    }
                    ids = ok;
                }
                if ids.is_empty() || groups.iter().any(|g| g.term == c.term && g.labels == c.labels()) {
                    continue;
                }
                let (common, idiom, plain_noun, function, reading_len, entry_common) = match self.entry(cache, ids[0]).await? {
                    Some(e) => (
                        e.k.iter().chain(&e.r).find(|f| f.t == c.term).map_or_else(|| e.is_common(), |f| f.c),
                        !e.s.is_empty() && e.s.iter().all(|s| s.p.iter().any(|p| p == "int" || p == "exp")),
                        !e.s.is_empty() && e.s.iter().all(|s| s.p == ["n"]),
                        FUNCTION_WORDS.contains(&c.term.as_str()) && e.s.iter().any(|s| s.p.iter().any(|p| matches!(p.as_str(), "prt" | "cop"))),
                        e.r.first().map_or(6, |r| r.t.chars().count()),
                        e.is_common(),
                    ),
                    None => (false, false, false, false, 6, false),
                };
                groups.push(Group { term: c.term.clone(), labels: c.labels(), ids, common, idiom, plain_noun, function, reading_len, entry_common });
            }
            if groups.is_empty() {
                continue;
            }
            // the reading of the span the segmenter likes best comes first (来た is the verb 来る, not the slang interjection)
            // (the word as it is gets a head start on its own inflected readings: いけない is not a form of いく)
            let mut keyed: Vec<(f32, Group)> = groups.into_iter().map(|g| (Self::score(&g, len, chars, i) * if g.labels.is_empty() { 1.5 } else { 1.0 }, g)).collect();
            keyed.sort_by(|a, b| b.0.total_cmp(&a.0));
            out.push(Hit { len, groups: keyed.into_iter().map(|(_, g)| g).collect() });
        }
        Ok(out)
    }

    /// How much the segmenter likes a word. Longer is better (a compound beats its parts), common beats rare, and a few
    /// priors keep the usual traps out: an inflection read into a few kana, a greeting that is really `word + particle`.
    fn score(g: &Group, span_len: usize, chars: &[char], i: usize) -> f32 {
        let len = span_len as f32;
        let mut s = len * len * (1.0 + 0.03 * (6usize.saturating_sub(g.reading_len)) as f32);
        if g.common {
            s *= 1.3;
        }
        let first = g;
        let kanji_led = chars[i] > '\u{4dff}' && !is_kana(chars[i]);
        if !first.labels.is_empty() {
            if kanji_led {
                // kanji + okurigana is strong evidence of an inflected verb or adjective
                s *= 1.4;
            } else {
                s *= 0.85;
                let lemma_kana = first.term.chars().count() <= 3 && first.term.chars().all(is_kana);
                if !g.entry_common {
                    s *= 0.6;
                    if lemma_kana {
                        s *= 0.5;
                    }
                }
            }
            if first.labels == ["stem"] {
                s *= 0.9; // the bare stem (食べ, 飲み) is a noun-like use: the exact word wins when there is one
            }
        }
        if g.plain_noun && !g.common && chars[i..i + span_len].iter().all(|&c| is_kana(c)) {
            s *= 0.5; // たんだ (a baseball term) is not what 来たんだ means
        }
        if g.idiom {
            s *= if g.common { 0.7 } else { 0.4 };
            // 今日は天気が…: the greeting こんにちは (an expression ending in the topic particle) is not what a sentence that goes on means
            let after = chars.get(i + span_len).copied().is_some_and(is_word_char);
            if after && span_len >= 3 && "はがをにでともへ".contains(chars[i + span_len - 1]) {
                s *= 0.4;
            }
        }
        if span_len == 1 && is_kana(chars[i]) {
            s *= 0.6;
        }
        if g.function && g.common && span_len <= 3 && first.labels.is_empty() {
            // は が を に です…: far more frequent than any two-kana noun they could be mistaken for (がい, いで, すね)
            s *= 2.5;
        }
        s
    }

    /// The best segmentation of `chars` (the path of the dynamic programme: start, length, and whether it is a dictionary word)
    /// and every hit it considered. A run of katakana that no dictionary word explains is kept as one piece: it is a name
    /// (フリーレン), not three unknown letters.
    async fn segment_chars(&self, cache: &mut Cache, chars: &[char]) -> Result<(Vec<(usize, usize, bool)>, Vec<Vec<Hit>>), LexiconError> {
        let n = chars.len();
        let mut all: Vec<Vec<Hit>> = Vec::with_capacity(n);
        for i in 0..n {
            all.push(if is_word_char(chars[i]) { self.hits_at(cache, chars, i).await? } else { Vec::new() });
        }
        let is_kata = |c: char| matches!(c, '\u{30a1}'..='\u{30fa}' | 'ー');
        // unknown katakana runs: (start → length)
        let mut runs: HashMap<usize, usize> = HashMap::new();
        let mut i = 0;
        while i < n {
            if is_kata(chars[i]) {
                let mut j = i;
                while j < n && is_kata(chars[j]) {
                    j += 1;
                }
                if j - i >= 2 {
                    runs.insert(i, j - i);
                }
                i = j;
            } else {
                i += 1;
            }
        }
        #[derive(Clone, Copy)]
        enum Pick {
            Hit(usize),
            Run(usize),
        }
        let mut best = vec![0f32; n + 1];
        let mut choice: Vec<Option<Pick>> = vec![None; n];
        let len_of = |all: &Vec<Vec<Hit>>, i: usize, p: Pick| match p {
            Pick::Hit(hi) => all[i][hi].len,
            Pick::Run(l) => l,
        };
        for i in (0..n).rev() {
            best[i] = best[i + 1];
            let mut options: Vec<(Pick, f32, usize)> = all[i].iter().enumerate().map(|(hi, h)| (Pick::Hit(hi), Self::score(&h.groups[0], h.len, chars, i), h.len)).collect();
            if let Some(&l) = runs.get(&i) {
                // less than the sum of any real words that cover the run, more than one short word and loose letters
                options.push((Pick::Run(l), 3.0 * l as f32, l));
            }
            for (p, sc, l) in options {
                let s = sc + best[i + l];
                // ties go to the longer piece
                if s > best[i] + 1e-6 || (choice[i].is_some_and(|c| (s - best[i]).abs() <= 1e-6 && l > len_of(&all, i, c))) {
                    best[i] = s;
                    choice[i] = Some(p);
                }
            }
        }
        let mut path = Vec::new();
        let mut i = 0;
        while i < n {
            match choice[i] {
                Some(p) => {
                    let l = len_of(&all, i, p);
                    path.push((i, l, matches!(p, Pick::Hit(_))));
                    i += l;
                }
                None => i += 1,
            }
        }
        Ok((path, all))
    }

    /// Displayable entries of a hit, the exact form first.
    async fn views(&self, cache: &mut Cache, hit: &Hit) -> Result<Vec<EntryView>, LexiconError> {
        let mut out: Vec<EntryView> = Vec::new();
        for g in &hit.groups {
            for &id in &g.ids {
                if out.iter().any(|v| v.id == id) {
                    continue;
                }
                if let Some(e) = self.entry(cache, id).await? {
                    out.push(self.view(id, &e, &g.term, &g.labels));
                    if out.len() >= MAX_ENTRIES {
                        return Ok(out);
                    }
                }
            }
        }
        Ok(out)
    }

    fn view(&self, id: u64, e: &StoredEntry, term: &str, labels: &[&'static str]) -> EntryView {
        let kanji_term = e.k.iter().find(|f| f.t == term);
        // readings that go with the matched form
        let readings: Vec<&Form> = match kanji_term {
            Some(k) => {
                let r: Vec<&Form> = e.r.iter().filter(|r| r.a.is_empty() || r.a.contains(&k.t)).collect();
                if r.is_empty() { e.r.iter().collect() } else { r }
            }
            None => {
                let r: Vec<&Form> = e.r.iter().filter(|r| r.t == term).collect();
                if r.is_empty() { e.r.iter().take(1).collect() } else { r }
            }
        };
        let reading = readings.first().map(|r| r.t.clone()).unwrap_or_default();
        let matched_form = kanji_term.or_else(|| e.r.iter().find(|r| r.t == term));
        let senses: Vec<SenseView> = e
            .s
            .iter()
            .filter(|s| match kanji_term {
                Some(k) => s.ak.is_empty() || s.ak.contains(&k.t),
                None => s.ar.is_empty() || s.ar.iter().any(|r| r == term),
            })
            .filter_map(|s| {
                let (lang, glosses) = pick(&self.langs, &s.l)?;
                Some(SenseView { pos: s.p.clone(), field: s.f.clone(), misc: s.m.clone(), info: s.i.clone(), glosses, lang })
            })
            .collect();
        let mut forms: Vec<OtherForm> = e.k.iter().filter(|f| f.t != term).map(|f| OtherForm { text: f.t.clone(), kind: "kanji", common: f.c, tags: f.g.clone() }).collect();
        forms.extend(e.r.iter().filter(|f| f.t != term && !readings.iter().any(|r| r.t == f.t)).map(|f| OtherForm { text: f.t.clone(), kind: "kana", common: f.c, tags: f.g.clone() }));
        EntryView {
            id,
            expression: term.to_string(),
            headword: e.k.first().map(|f| f.t.clone()).unwrap_or_else(|| e.r[0].t.clone()),
            reading,
            readings: readings.iter().map(|r| Reading { text: r.t.clone(), common: r.c, downsteps: r.p.clone() }).collect(),
            common: matched_form.map_or_else(|| e.is_common(), |f| f.c),
            tags: matched_form.map(|f| f.g.clone()).unwrap_or_default(),
            pitch: readings.iter().filter(|r| !r.p.is_empty()).map(|r| Pitch { reading: r.t.clone(), downsteps: r.p.clone() }).collect(),
            senses,
            forms,
            deinflection: labels.to_vec(),
        }
    }

    /// The word under the click. `idx` is the clicked character of `text`; `span` forces the word (from the alternatives
    /// the previous answer offered) instead of letting the segmenter choose.
    pub async fn lookup(&self, text: &str, idx: usize, span: Option<(usize, usize)>) -> Result<Lookup, LexiconError> {
        let all_chars: Vec<char> = text.chars().collect();
        if idx >= all_chars.len() || !is_word_char(all_chars[idx]) {
            return Ok(Lookup::default());
        }
        // a window around the click: subtitles are short, but a pasted paragraph must not make a click slow
        let from = idx.saturating_sub(WINDOW_BEFORE);
        let to = (idx + WINDOW_AFTER).min(all_chars.len());
        let chars = &all_chars[from..to];
        let at = idx - from;
        let mut cache = Cache::default();

        let (start, len, hit) = match span {
            Some((s, e)) if s <= idx && idx < e && e - s <= MAX_SPAN && s >= from && e <= to => {
                let hits = self.hits_at(&mut cache, chars, s - from).await?;
                let Some(h) = hits.into_iter().find(|h| h.len == e - s) else { return Ok(Lookup::default()) };
                (s - from, e - s, h)
            }
            _ => {
                let (path, mut all) = self.segment_chars(&mut cache, chars).await?;
                let Some(&(s, l, is_hit)) = path.iter().find(|&&(s, l, _)| s <= at && at < s + l) else { return Ok(Lookup::default()) };
                if !is_hit {
                    // an unknown run (a name in katakana): the run itself, nothing to show for it
                    let surface: String = chars[s..s + l].iter().collect();
                    return Ok(Lookup { token: Some(Span { start: from + s, end: from + s + l, surface }), entries: Vec::new(), alternatives: Vec::new() });
                }
                let hi = all[s].iter().position(|h| h.len == l).expect("the path only holds hits");
                let h = all[s].swap_remove(hi);
                // alternatives: the other words that contain the click
                let mut alts: Vec<(usize, usize)> = Vec::new();
                for (st, hits) in all.iter().enumerate().take(at + 1) {
                    for h2 in hits {
                        if st + h2.len > at && !(st == s && h2.len == l) {
                            alts.push((st, h2.len));
                        }
                    }
                }
                alts.sort_by_key(|&(st, l)| (std::cmp::Reverse(l), st));
                alts.truncate(MAX_ALTERNATIVES);
                let entries = self.views(&mut cache, &h).await?;
                let surface: String = chars[s..s + l].iter().collect();
                let alternatives = alts.into_iter().map(|(st, l)| Span { start: from + st, end: from + st + l, surface: chars[st..st + l].iter().collect() }).collect();
                return Ok(Lookup { token: Some(Span { start: from + s, end: from + s + l, surface }), entries, alternatives });
            }
        };
        let entries = self.views(&mut cache, &hit).await?;
        let surface: String = chars[start..start + len].iter().collect();
        Ok(Lookup { token: Some(Span { start: from + start, end: from + start + len, surface }), entries, alternatives: Vec::new() })
    }

    /// Longest-first reading of `text` from `char_idx`, as one legacy [`DictEntry`] (the first entry of [`lookup`](Self::lookup)).
    pub async fn lookup_at(&self, text: &str, char_idx: usize) -> Result<Option<DictEntry>, LexiconError> {
        let l = self.lookup(text, char_idx, None).await?;
        Ok(match (l.token, l.entries.first()) {
            (Some(t), Some(e)) => Some(legacy(e, &t.surface)),
            _ => None,
        })
    }

    /// The whole `text` cut into words (what the sentence analysis shows). Characters that are no word are their own segments.
    pub async fn segment(&self, text: &str) -> Result<Vec<Segment>, LexiconError> {
        let chars: Vec<char> = text.chars().take(400).collect();
        let mut cache = Cache::default();
        let (path, mut all) = self.segment_chars(&mut cache, &chars).await?;
        let mut out = Vec::new();
        let mut i = 0;
        let mut next = path.into_iter().peekable();
        while i < chars.len() {
            match next.peek().copied() {
                Some((s, l, is_hit)) if s == i => {
                    next.next();
                    let entry = if is_hit {
                        let hi = all[s].iter().position(|h| h.len == l).expect("the path only holds hits");
                        let hit = all[s].swap_remove(hi);
                        self.views(&mut cache, &hit).await?.into_iter().next()
                    } else {
                        None
                    };
                    out.push(Segment { span: Span { start: s, end: s + l, surface: chars[s..s + l].iter().collect() }, entry });
                    i += l;
                }
                _ => {
                    if !chars[i].is_whitespace() {
                        out.push(Segment { span: Span { start: i, end: i + 1, surface: chars[i].to_string() }, entry: None });
                    }
                    i += 1;
                }
            }
        }
        Ok(out)
    }
}

/// The flat shape the flashcards and the legacy callers use.
pub fn legacy(e: &EntryView, matched: &str) -> DictEntry {
    let mut langs: Vec<String> = Vec::new();
    let mut glosses: Vec<String> = Vec::new();
    for s in &e.senses {
        if !langs.contains(&s.lang) {
            langs.push(s.lang.clone());
        }
        glosses.extend(s.glosses.iter().cloned());
    }
    glosses.truncate(6);
    DictEntry {
        expression: e.headword.clone(),
        reading: e.reading.clone(),
        is_common: e.common,
        pos: e.senses.first().map(|s| s.pos.join(",")).unwrap_or_default(),
        glosses,
        langs,
        matched: matched.to_string(),
    }
}

/// Glosses of one sense for the display languages `langs`: the first preferred language that has some, then English,
/// then whatever the sense has (in a stable order).
fn pick(langs: &[String], by_lang: &BTreeMap<String, Vec<String>>) -> Option<(String, Vec<String>)> {
    let wanted = langs.iter().map(String::as_str).chain([FALLBACK_LANG]);
    for l in wanted {
        if let Some(g) = by_lang.get(l).filter(|g| !g.is_empty()) {
            return Some((l.to_string(), g.clone()));
        }
    }
    by_lang.iter().find(|(_, g)| !g.is_empty()).map(|(l, g)| (l.clone(), g.clone()))
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Lexicon for Dictionary {
    /// The best entry for a term (first of the ranked list).
    async fn lookup_exact(&self, term: &str) -> Result<Option<DictEntry>, LexiconError> {
        let mut cache = Cache::default();
        let Some(ids) = self.term_ids(&mut cache, term).await? else { return Ok(None) };
        let Some(e) = self.entry(&mut cache, ids[0]).await? else { return Ok(None) };
        Ok(Some(legacy(&self.view(ids[0], &e, term, &[]), term)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn langs(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }
    fn by_lang(v: serde_json::Value) -> BTreeMap<String, Vec<String>> {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn the_preferred_language_wins_sense_by_sense_with_english_as_fallback() {
        let s1 = by_lang(json!({ "eng": ["school"], "fre": ["école"] }));
        let s2 = by_lang(json!({ "eng": ["educational institution"] }));
        assert_eq!(pick(&langs(&["fre"]), &s1), Some(("fre".into(), vec!["école".into()])));
        assert_eq!(pick(&langs(&["fre"]), &s2), Some(("eng".into(), vec!["educational institution".into()])), "no French gloss: English");
        assert_eq!(pick(&langs(&["eng"]), &s1).unwrap().0, "eng");
    }

    #[test]
    fn preferences_are_tried_in_order() {
        let s = by_lang(json!({ "eng": ["a"], "ger": ["b"], "rus": ["c"] }));
        assert_eq!(pick(&langs(&["spa", "rus", "ger"]), &s).unwrap().1, vec!["c"]);
        assert_eq!(pick(&langs(&["spa"]), &s).unwrap().1, vec!["a"], "no preferred language: English");
    }

    #[test]
    fn a_sense_without_english_or_preference_still_shows_something() {
        let s = by_lang(json!({ "hun": ["x"], "ger": ["y"] }));
        assert_eq!(pick(&langs(&["fre"]), &s), Some(("ger".into(), vec!["y".into()])));
        assert_eq!(pick(&langs(&["fre"]), &BTreeMap::new()), None);
    }

    #[test]
    fn language_codes_are_validated() {
        assert_eq!(normalize_langs(&[" FRE ".into(), "eng".into(), "fre".into()]).unwrap(), vec!["fre", "eng"]);
        assert!(normalize_langs(&[]).is_err());
        assert!(normalize_langs(&["fr".into()]).is_err());
        assert!(normalize_langs(&["f-e".into()]).is_err());
        assert!(normalize_langs(&["aaa", "bbb", "ccc", "ddd", "eee", "fff"].map(String::from)).is_err());
    }

    fn word() -> serde_json::Value {
        json!({"id": "1", "kanji": [{"common": true, "text": "今日", "tags": []}, {"common": false, "text": "今日", "tags": ["rK"]}],
               "kana": [{"common": true, "text": "きょう", "appliesToKanji": ["*"], "pitch": [1]}, {"common": false, "text": "こんにち", "appliesToKanji": ["今日"]}],
               "sense": [{"partOfSpeech": ["n-adv", "n-t"], "appliesToKanji": ["*"], "misc": [], "gloss": [{"lang": "eng", "text": "today"}, {"lang": "fre", "text": "aujourd'hui"}]},
                         {"partOfSpeech": ["n-adv"], "appliesToKana": ["こんにち"], "misc": ["uk"], "gloss": [{"lang": "eng", "text": "these days"}]}]})
    }

    #[test]
    fn a_word_of_the_asset_becomes_a_compact_stored_entry() {
        let (id, e) = StoredEntry::from_word(&word()).unwrap();
        assert_eq!(id, 1);
        assert_eq!(e.k.len(), 2);
        assert_eq!(e.r[0].p, vec![1]);
        assert!(e.r[0].a.is_empty(), "`*` means every kanji form: nothing is stored");
        assert_eq!(e.r[1].a, vec!["今日"]);
        assert_eq!(e.s[1].ar, vec!["こんにち"]);
        let s = serde_json::to_string(&e).unwrap();
        assert!(!s.contains("\"c\":false") && !s.contains("\"g\":[]"), "{s}");
        assert_eq!(serde_json::from_str::<StoredEntry>(&s).unwrap(), e);
        assert!(StoredEntry::from_word(&json!({"id": 2, "kana": []})).is_none(), "no reading: not a word");
    }

    #[test]
    fn terms_are_ranked_common_primary_first_and_rare_forms_last() {
        let (_, e) = StoredEntry::from_word(&word()).unwrap();
        let t: HashMap<String, u8> = e.ranked_terms().into_iter().collect();
        assert!(t["きょう"] > t["こんにち"], "a common reading beats a rare one");
        // the usually-kana word: the reading is primary
        let w = json!({"id": 3, "kanji": [{"common": false, "text": "有難う"}], "kana": [{"common": true, "text": "ありがとう"}],
                       "sense": [{"partOfSpeech": ["int"], "misc": ["uk"], "gloss": [{"lang": "eng", "text": "thank you"}]}]});
        let (_, e) = StoredEntry::from_word(&w).unwrap();
        let t: HashMap<String, u8> = e.ranked_terms().into_iter().collect();
        assert!(t["ありがとう"] > t["有難う"]);
    }

    #[test]
    fn views_restrict_readings_and_senses_to_the_matched_form() {
        let (id, e) = StoredEntry::from_word(&word()).unwrap();
        let d = Dictionary { db: Arc::new(NoDb), langs: vec!["fre".into()], format: FORMAT };
        let v = d.view(id, &e, "今日", &[]);
        assert_eq!(v.reading, "きょう");
        assert_eq!(v.readings.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["きょう", "こんにち"]);
        assert_eq!(v.pitch, vec![Pitch { reading: "きょう".into(), downsteps: vec![1] }]);
        assert_eq!(v.senses.len(), 2);
        assert_eq!(v.senses[0].glosses, vec!["aujourd'hui"]);
        assert_eq!(v.senses[0].pos, vec!["n-adv", "n-t"]);
        // matched through a reading: the senses restricted to the other reading are left out
        let v = d.view(id, &e, "きょう", &[]);
        assert_eq!(v.reading, "きょう");
        assert_eq!(v.senses.len(), 1, "`these days` only goes with こんにち");
        let v = d.view(id, &e, "こんにち", &[]);
        assert_eq!(v.reading, "こんにち");
        assert_eq!(v.senses.len(), 2);
        assert_eq!(v.senses[1].glosses, vec!["these days"]);
        assert_eq!(v.expression, "こんにち");
        assert_eq!(v.headword, "今日");
    }

    struct NoDb;
    #[async_trait::async_trait]
    impl StorageBackend for NoDb {
        async fn get(&self, _: &str, _: &str) -> Result<Option<immersion_platform::Json>, immersion_platform::PlatformError> {
            Ok(None)
        }
        async fn put(&self, _: &str, _: &str, _: &immersion_platform::Json) -> Result<(), immersion_platform::PlatformError> {
            Ok(())
        }
        async fn put_many(&self, _: &str, _: &[(String, immersion_platform::Json)]) -> Result<(), immersion_platform::PlatformError> {
            Ok(())
        }
        async fn delete(&self, _: &str, _: &str) -> Result<bool, immersion_platform::PlatformError> {
            Ok(false)
        }
        async fn delete_prefix(&self, _: &str, _: &str) -> Result<u64, immersion_platform::PlatformError> {
            Ok(0)
        }
        async fn list(&self, _: &str, _: &str) -> Result<Vec<(String, immersion_platform::Json)>, immersion_platform::PlatformError> {
            Ok(vec![])
        }
        async fn next_id(&self, _: &str) -> Result<i64, immersion_platform::PlatformError> {
            Ok(1)
        }
    }
}
