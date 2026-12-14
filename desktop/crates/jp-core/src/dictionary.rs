use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::deconjugate::deconjugate_candidates;
use crate::furigana::{is_kanji, katakana_to_hiragana};
use crate::tokenizer::JpToken;

/// Supported dictionary definition languages backed by JMdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DictLanguage {
    #[default]
    English,
    French,
    Spanish,
    German,
    Russian,
}

impl DictLanguage {
    pub const ALL: [Self; 5] = [
        Self::English,
        Self::French,
        Self::Spanish,
        Self::German,
        Self::Russian,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::French => "fr",
            Self::Spanish => "es",
            Self::German => "de",
            Self::Russian => "ru",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::French => "Français",
            Self::Spanish => "Español",
            Self::German => "Deutsch",
            Self::Russian => "Русский",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::English => "EN",
            Self::French => "FR",
            Self::Spanish => "ES",
            Self::German => "DE",
            Self::Russian => "RU",
        }
    }
}

/// Vocabulary mastery state (inspired by JitenReader / LingQ).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WordStatus {
    Unknown = 0,
    Learning = 1,
    Known = 2,
    Mastered = 4,
    Ignored = 3,
}

impl WordStatus {
    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => Self::Learning,
            2 => Self::Known,
            3 => Self::Ignored,
            4 => Self::Mastered,
            _ => Self::Unknown,
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Unknown => "New",
            Self::Learning => "Learning",
            Self::Known => "Known",
            Self::Mastered => "Mastered",
            Self::Ignored => "Ignored",
        }
    }

    pub fn label_fr(self) -> &'static str {
        match self {
            Self::Unknown => "Nouveau",
            Self::Learning => "En cours",
            Self::Known => "Connu",
            Self::Mastered => "Maîtrisé",
            Self::Ignored => "Ignoré",
        }
    }

    pub fn counts_as_known(self) -> bool {
        matches!(self, Self::Known | Self::Mastered | Self::Ignored)
    }
}

/// Numbered sense of a JMdict entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictSense {
    pub pos: Vec<String>,
    pub glosses: Vec<String>,
}

/// Complete dictionary entry (JitenReader / Yomitan style).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictEntry {
    pub seq_id: String,
    pub expression: String,
    pub reading: String,
    pub is_common: bool,
    pub pos_summary: String,
    pub senses_fr: Vec<DictSense>,
    pub senses_en: Vec<DictSense>,
    /// Additional languages keyed by ISO 639-1 code ("es", "de", "ru").
    #[serde(default)]
    pub senses_other: HashMap<String, Vec<DictSense>>,
    /// Surface/dictionary term that matched this entry.
    #[serde(default)]
    pub matched_term: String,
}

impl DictEntry {
    /// Returns `(senses, used_english_fallback)` for the selected dictionary language.
    pub fn senses_for(&self, lang: DictLanguage) -> (&[DictSense], bool) {
        match lang {
            DictLanguage::English => (&self.senses_en, false),
            DictLanguage::French => {
                if !self.senses_fr.is_empty() {
                    (&self.senses_fr, false)
                } else {
                    (&self.senses_en, !self.senses_en.is_empty())
                }
            }
            DictLanguage::Spanish | DictLanguage::German | DictLanguage::Russian => {
                if let Some(s) = self.senses_other.get(lang.code())
                    && !s.is_empty()
                {
                    return (s.as_slice(), false);
                }
                (&self.senses_en, !self.senses_en.is_empty())
            }
        }
    }
}

/// Individual Kanji breakdown (KANJIDIC2).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KanjiInfo {
    pub literal: String,
    pub on_readings: Vec<String>,
    pub kun_readings: Vec<String>,
    pub meanings_fr: Vec<String>,
    pub meanings_en: Vec<String>,
    #[serde(default)]
    pub meanings_es: Vec<String>,
    pub strokes: Option<u32>,
    pub jlpt: Option<u32>,
    pub frequency: Option<u32>,
}

impl KanjiInfo {
    /// Returns `(meanings, used_english_fallback)` for the selected dictionary language.
    pub fn meanings_for(&self, lang: DictLanguage) -> (&[String], bool) {
        match lang {
            DictLanguage::English => (&self.meanings_en, false),
            DictLanguage::French => {
                if !self.meanings_fr.is_empty() {
                    (&self.meanings_fr, false)
                } else {
                    (&self.meanings_en, !self.meanings_en.is_empty())
                }
            }
            DictLanguage::Spanish => {
                if !self.meanings_es.is_empty() {
                    (&self.meanings_es, false)
                } else {
                    (&self.meanings_en, !self.meanings_en.is_empty())
                }
            }
            DictLanguage::German | DictLanguage::Russian => {
                (&self.meanings_en, !self.meanings_en.is_empty())
            }
        }
    }
}

/// JitenReader-style score for a single subtitle line.
#[derive(Debug, Clone, Default)]
pub struct SentenceScore {
    pub content_words: usize,
    pub known_words: usize,
    pub unknown_words: Vec<String>,
    /// True if the sentence has at least 2 content words and exactly 1 unknown word.
    pub is_i_plus_one: bool,
}

/// Episode comprehension statistics (Jiten.moe style).
#[derive(Debug, Clone, Default)]
pub struct EpisodeCoverage {
    pub total_content_occurrences: usize,
    pub known_occurrences: usize,
    pub unique_unknown: usize,
    pub i_plus_one_cues: usize,
}

impl EpisodeCoverage {
    pub fn comprehension_pct(&self) -> f32 {
        if self.total_content_occurrences == 0 {
            100.0
        } else {
            (self.known_occurrences as f32 / self.total_content_occurrences as f32) * 100.0
        }
    }
}

/// Unified SQLite database: Multi-language JMdict + KANJIDIC2 + Kanjium Pitch Accents + User Vocab.
pub struct JpDatabase {
    conn: Connection,
}

impl JpDatabase {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path.as_ref())
            .with_context(|| format!("Failed to open database {:?}", path.as_ref()))?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;

            CREATE TABLE IF NOT EXISTS jmdict_entries (
                seq_id TEXT PRIMARY KEY,
                headword TEXT NOT NULL,
                reading TEXT NOT NULL,
                is_common INTEGER NOT NULL DEFAULT 0,
                pos_summary TEXT NOT NULL,
                senses_fr TEXT NOT NULL,
                senses_en TEXT NOT NULL,
                senses_other TEXT NOT NULL DEFAULT '{}'
            );

            CREATE TABLE IF NOT EXISTS jmdict_terms (
                term TEXT NOT NULL,
                seq_id TEXT NOT NULL,
                is_primary INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_jmdict_terms_term ON jmdict_terms(term);

            CREATE TABLE IF NOT EXISTS kanji_entries (
                literal TEXT PRIMARY KEY,
                on_readings TEXT NOT NULL,
                kun_readings TEXT NOT NULL,
                meanings_fr TEXT NOT NULL,
                meanings_en TEXT NOT NULL,
                meanings_es TEXT NOT NULL DEFAULT '[]',
                strokes INTEGER,
                jlpt INTEGER,
                frequency INTEGER
            );

            CREATE TABLE IF NOT EXISTS user_vocab (
                lemma TEXT PRIMARY KEY,
                status INTEGER NOT NULL DEFAULT 0,
                seen_count INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS pitch_accents (
                expression TEXT NOT NULL,
                reading TEXT NOT NULL,
                accents TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_pitch_expr ON pitch_accents(expression);
            ",
        )?;

        // Non-destructive migrations for databases created prior to v1.0.0
        let _ = self.conn.execute(
            "ALTER TABLE jmdict_entries ADD COLUMN senses_other TEXT NOT NULL DEFAULT '{}'",
            [],
        );
        let _ = self.conn.execute(
            "ALTER TABLE kanji_entries ADD COLUMN meanings_es TEXT NOT NULL DEFAULT '[]'",
            [],
        );

        Ok(())
    }

    pub fn dict_entry_count(&self) -> usize {
        self.conn
            .query_row("SELECT COUNT(*) FROM jmdict_entries", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0) as usize
    }

    pub fn kanji_entry_count(&self) -> usize {
        self.conn
            .query_row("SELECT COUNT(*) FROM kanji_entries", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0) as usize
    }

    pub fn pitch_entry_count(&self) -> usize {
        self.conn
            .query_row("SELECT COUNT(*) FROM pitch_accents", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0) as usize
    }

    /// Looks up dictionary entries starting at `token_idx` using English prioritization.
    pub fn lookup_at_token(&self, tokens: &[JpToken], token_idx: usize) -> Result<Vec<DictEntry>> {
        self.lookup_at_token_lang(tokens, token_idx, DictLanguage::English)
    }

    /// JitenReader / Yomitan-style longest-match + rule-based deconjugation lookup at `token_idx`,
    /// prioritizing entries that contain translations in `lang`.
    pub fn lookup_at_token_lang(
        &self,
        tokens: &[JpToken],
        token_idx: usize,
        lang: DictLanguage,
    ) -> Result<Vec<DictEntry>> {
        let Some(tok) = tokens.get(token_idx) else {
            return Ok(Vec::new());
        };

        let mut cand_scores: HashMap<String, (usize, usize)> = HashMap::new();
        let mut seq_order = 0usize;
        let mut push_cand = |s: &str, prio: usize| {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return;
            }
            if let Some(entry) = cand_scores.get_mut(trimmed) {
                if prio > entry.0 {
                    entry.0 = prio;
                }
            } else {
                cand_scores.insert(trimmed.to_string(), (prio, seq_order));
                seq_order += 1;
            }
        };

        // 1. Forward multi-token compounds (2..=4 tokens starting at token_idx)
        let max_span = (tokens.len() - token_idx).min(4);
        for span_len in (2..=max_span).rev() {
            let slice = &tokens[token_idx..token_idx + span_len];
            let surf_concat: String = slice.iter().map(|t| t.surface.as_str()).collect();
            let base_prio = 100 + span_len * 10;
            push_cand(&surf_concat, base_prio);

            let mut deconj_concat = String::new();
            for (k, part) in slice.iter().enumerate() {
                if k + 1 == slice.len() {
                    deconj_concat.push_str(&part.base_form);
                } else {
                    deconj_concat.push_str(&part.surface);
                }
            }
            push_cand(&deconj_concat, base_prio);

            for d in deconjugate_candidates(&surf_concat).into_iter().take(12) {
                push_cand(&d, 96 + span_len * 8);
            }
        }

        // 2. Suru-verb boost when hovering `する` / `している` / `された` after a noun (e.g. 勉強している -> 勉強する)
        if tok.base_form == "する" && token_idx > 0 {
            let prev = &tokens[token_idx - 1];
            push_cand(&format!("{}する", prev.surface), 95);
            push_cand(&format!("{}する", prev.base_form), 95);
            push_cand(&prev.surface, 92);
            push_cand(&prev.base_form, 92);
        }

        // 3. Raw character-prefix longest-match + Yomitan deconjugation across tokens[token_idx..]
        // Rescues compounds/slang/conjugations that IPADIC split across unexpected token boundaries.
        let mut raw_window = String::new();
        for t in tokens[token_idx..].iter().take(5) {
            raw_window.push_str(&t.surface);
        }
        let window_chars: Vec<char> = raw_window.chars().collect();
        let min_prefix = tok.surface.chars().count().max(1);
        let max_prefix = window_chars.len().min(14);
        for len in (min_prefix..=max_prefix).rev() {
            let prefix: String = window_chars[..len].iter().collect();
            let prio = if len > min_prefix {
                80 + len * 4
            } else {
                64
            };
            for d in deconjugate_candidates(&prefix) {
                push_cand(&d, prio);
            }
        }

        // 4. Single token candidates (IPADIC base_form, surface, rule-based deconjugations, reading)
        push_cand(&tok.base_form, 70);
        push_cand(&tok.surface, 68);
        for d in deconjugate_candidates(&tok.surface) {
            push_cand(&d, 62);
        }
        for d in deconjugate_candidates(&tok.base_form) {
            push_cand(&d, 60);
        }
        if !tok.reading_hira.is_empty() {
            push_cand(&tok.reading_hira, 15);
        }
        let hira_base = katakana_to_hiragana(&tok.base_form);
        if hira_base != tok.base_form {
            push_cand(&hira_base, 25);
        }

        // 4b. Pieces of a fused compound (生徒会長 → 生徒, 会長) stay reachable below the compound
        for part in &tok.parts {
            let worth_listing = part.surface.chars().any(is_kanji) || part.surface.chars().count() >= 3;
            if part.is_clickable() && part.pos.is_content_word() && worth_listing {
                push_cand(&part.base_form, 40);
                push_cand(&part.surface, 38);
            }
        }

        // 5. Enclosing compound windows (when hovering the 2nd or 3rd token of a split compound)
        if token_idx > 0 {
            for start in token_idx.saturating_sub(2)..token_idx {
                for end in (token_idx + 1)..=(tokens.len().min(start + 3)) {
                    if end - start < 2 {
                        continue;
                    }
                    let slice = &tokens[start..end];
                    let surf_concat: String = slice.iter().map(|t| t.surface.as_str()).collect();
                    push_cand(&surf_concat, 45);
                    let mut deconj_concat = String::new();
                    for (k, part) in slice.iter().enumerate() {
                        if k + 1 == slice.len() {
                            deconj_concat.push_str(&part.base_form);
                        } else {
                            deconj_concat.push_str(&part.surface);
                        }
                    }
                    push_cand(&deconj_concat, 45);
                }
            }
        }

        let mut candidates: Vec<(String, usize, usize)> = cand_scores
            .into_iter()
            .map(|(term, (prio, ord))| (term, prio, ord))
            .collect();
        candidates.sort_by_key(|(_, prio, ord)| (Reverse(*prio), *ord));

        let mut seen_seq = HashSet::new();
        let mut out = Vec::new();

        let mut stmt = self.conn.prepare_cached(
            "
            SELECT e.seq_id, e.headword, e.reading, e.is_common, e.pos_summary,
                   e.senses_fr, e.senses_en, COALESCE(e.senses_other, '{}'), t.is_primary
            FROM jmdict_terms t
            JOIN jmdict_entries e ON e.seq_id = t.seq_id
            WHERE t.term = ?1
            ORDER BY t.is_primary DESC, e.is_common DESC
            LIMIT 8
            ",
        )?;

        for (cand, _, _) in &candidates {
            let rows = stmt.query_map(params![cand], |row| {
                let fr_raw: String = row.get(5)?;
                let en_raw: String = row.get(6)?;
                let other_raw: String = row.get(7)?;
                let is_primary: i64 = row.get(8)?;
                Ok((
                    DictEntry {
                        seq_id: row.get(0)?,
                        expression: row.get(1)?,
                        reading: row.get(2)?,
                        is_common: row.get::<_, i64>(3)? != 0,
                        pos_summary: row.get(4)?,
                        senses_fr: serde_json::from_str(&fr_raw).unwrap_or_default(),
                        senses_en: serde_json::from_str(&en_raw).unwrap_or_default(),
                        senses_other: serde_json::from_str(&other_raw).unwrap_or_default(),
                        matched_term: cand.clone(),
                    },
                    is_primary,
                ))
            })?;

            let mut batch: Vec<(DictEntry, i64)> = Vec::new();
            for r in rows {
                let item = r?;
                // Avoid pure-kana homophone noise when the subtitle token uses Kanji
                if cand == &tok.reading_hira
                    && tok.surface != tok.reading_hira
                    && item.0.expression != tok.base_form
                    && item.0.expression != tok.surface
                {
                    continue;
                }
                batch.push(item);
            }

            batch.sort_by(|(a, pa), (b, pb)| {
                let (sa, fa) = a.senses_for(lang);
                let (sb, fb) = b.senses_for(lang);
                let has_a = !sa.is_empty() && !fa;
                let has_b = !sb.is_empty() && !fb;
                pb.cmp(pa)
                    .then_with(|| has_b.cmp(&has_a))
                    .then_with(|| b.is_common.cmp(&a.is_common))
            });

            for (entry, _) in batch {
                if seen_seq.insert(entry.seq_id.clone()) {
                    out.push(entry);
                    if out.len() >= 8 {
                        return Ok(out);
                    }
                }
            }
        }

        Ok(out)
    }

    /// Looks up KANJIDIC2 entries for every Kanji character present in `text` in order of appearance.
    pub fn lookup_kanji_in_word(&self, text: &str) -> Result<Vec<KanjiInfo>> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut stmt = self.conn.prepare_cached(
            "
            SELECT literal, on_readings, kun_readings, meanings_fr, meanings_en,
                   COALESCE(meanings_es, '[]'), strokes, jlpt, frequency
            FROM kanji_entries
            WHERE literal = ?1
            ",
        )?;

        for ch in text.chars() {
            if !is_kanji(ch) || ch == '々' {
                continue;
            }
            let s = ch.to_string();
            if !seen.insert(s.clone()) {
                continue;
            }
            if let Ok(info) = stmt.query_row(params![s], |row| {
                let on_j: String = row.get(1)?;
                let kun_j: String = row.get(2)?;
                let fr_j: String = row.get(3)?;
                let en_j: String = row.get(4)?;
                let es_j: String = row.get(5)?;
                Ok(KanjiInfo {
                    literal: row.get(0)?,
                    on_readings: serde_json::from_str(&on_j).unwrap_or_default(),
                    kun_readings: serde_json::from_str(&kun_j).unwrap_or_default(),
                    meanings_fr: serde_json::from_str(&fr_j).unwrap_or_default(),
                    meanings_en: serde_json::from_str(&en_j).unwrap_or_default(),
                    meanings_es: serde_json::from_str(&es_j).unwrap_or_default(),
                    strokes: row.get(6)?,
                    jlpt: row.get(7)?,
                    frequency: row.get(8)?,
                })
            }) {
                out.push(info);
            }
        }
        Ok(out)
    }

    pub fn word_status(&self, lemma: &str) -> WordStatus {
        self.conn
            .query_row(
                "SELECT status FROM user_vocab WHERE lemma = ?1",
                params![lemma],
                |r| r.get::<_, i64>(0),
            )
            .map(WordStatus::from_i64)
            .unwrap_or(WordStatus::Unknown)
    }

    pub fn set_word_status(&self, lemma: &str, status: WordStatus) -> Result<()> {
        self.conn.execute(
            "INSERT INTO user_vocab (lemma, status, seen_count)
             VALUES (?1, ?2, 1)
             ON CONFLICT(lemma) DO UPDATE SET status = excluded.status",
            params![lemma, status as i64],
        )?;
        Ok(())
    }

    pub fn known_word_count(&self) -> usize {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM user_vocab WHERE status IN (1, 2, 4)",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize
    }

    /// Syncs known & learning words imported from Anki in a single transaction,
    /// without overwriting words already marked `Mastered` or `Ignored` in Mirukana.
    pub fn sync_anki_known_and_learning(
        &mut self,
        known: &[String],
        learning: &[String],
    ) -> Result<(usize, usize)> {
        let tx = self.conn.transaction()?;
        let mut added_known = 0usize;
        let mut added_learning = 0usize;

        {
            let mut stmt_known = tx.prepare(
                "INSERT INTO user_vocab (lemma, status, seen_count)
                 VALUES (?1, 2, 1)
                 ON CONFLICT(lemma) DO UPDATE SET
                    status = CASE WHEN user_vocab.status IN (3, 4) THEN user_vocab.status ELSE 2 END",
            )?;
            for w in known {
                let t = w.trim();
                if !t.is_empty() && stmt_known.execute(params![t]).is_ok() {
                    added_known += 1;
                }
            }

            let mut stmt_learn = tx.prepare(
                "INSERT INTO user_vocab (lemma, status, seen_count)
                 VALUES (?1, 1, 1)
                 ON CONFLICT(lemma) DO UPDATE SET
                    status = CASE WHEN user_vocab.status IN (2, 3, 4) THEN user_vocab.status ELSE 1 END",
            )?;
            for w in learning {
                let t = w.trim();
                if !t.is_empty() && stmt_learn.execute(params![t]).is_ok() {
                    added_learning += 1;
                }
            }
        }

        tx.commit()?;
        Ok((added_known, added_learning))
    }

    /// Looks up Pitch Accent numbers (0 = Heiban, 1 = Atamadaka, 2.. = Nakadaka/Odaka).
    pub fn lookup_pitch(&self, expression: &str, reading: &str) -> Vec<u8> {
        let target_hira = katakana_to_hiragana(reading);
        let mut stmt = match self.conn.prepare_cached(
            "SELECT reading, accents FROM pitch_accents WHERE expression = ?1 LIMIT 16",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map(params![expression], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        let mut exact_reading_accents = Vec::new();
        let mut fallback_accents = Vec::new();

        for row in rows.flatten() {
            let (row_read, raw_acc) = row;
            let row_hira = katakana_to_hiragana(&row_read);
            let parsed = parse_pitch_numbers(&raw_acc);
            if parsed.is_empty() {
                continue;
            }
            if !target_hira.is_empty() && (row_hira == target_hira || row_read == target_hira) {
                for p in parsed {
                    if !exact_reading_accents.contains(&p) {
                        exact_reading_accents.push(p);
                    }
                }
            } else {
                for p in parsed {
                    if !fallback_accents.contains(&p) {
                        fallback_accents.push(p);
                    }
                }
            }
        }

        if !exact_reading_accents.is_empty() {
            exact_reading_accents
        } else {
            fallback_accents
        }
    }

    /// Imports Kanjium Pitch Accent TSV (`expression \t reading \t accents`).
    pub fn import_pitch_accents_tsv(&mut self, path: &Path) -> Result<usize> {
        if !path.exists() {
            return Ok(0);
        }
        self.conn.execute_batch(
            "
            PRAGMA synchronous = OFF;
            DROP INDEX IF EXISTS idx_pitch_expr;
            DELETE FROM pitch_accents;
            ",
        )?;

        let f = File::open(path).with_context(|| format!("Failed to open {:?}", path))?;
        let reader = BufReader::with_capacity(256 * 1024, f);
        let mut count = 0usize;

        {
            let tx = self.conn.transaction()?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO pitch_accents (expression, reading, accents) VALUES (?1, ?2, ?3)",
                )?;
                for line in reader.lines() {
                    let line = line?;
                    let trimmed = line.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        continue;
                    }
                    let mut cols = trimmed.split('\t');
                    let Some(expr) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let Some(read_col) = cols.next().map(str::trim) else {
                        continue;
                    };
                    let Some(acc_col) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let reading = if read_col.is_empty() { expr } else { read_col };
                    let _ = stmt.execute(params![expr, reading, acc_col]);
                    count += 1;
                }
            }
            tx.commit()?;
        }

        self.conn.execute_batch(
            "
            CREATE INDEX IF NOT EXISTS idx_pitch_expr ON pitch_accents(expression);
            PRAGMA synchronous = NORMAL;
            ",
        )?;

        Ok(count)
    }

    /// Safely upgrades an older `%APPDATA%\Mirukana\mirukana_vocab.sqlite3` database when a newer
    /// bundled dictionary (`PRAGMA user_version >= min_version`) is shipped, preserving all `user_vocab`.
    pub fn migrate_bundled_db_preserving_vocab(
        bundled_src: &Path,
        user_dest: &Path,
        min_version: i64,
    ) -> Result<bool> {
        let Ok(meta) = std::fs::metadata(bundled_src) else {
            return Ok(false);
        };
        if meta.len() <= 100_000 {
            return Ok(false);
        }

        let src_ver: i64 = {
            let src_conn = Connection::open(bundled_src)?;
            src_conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap_or(0)
        };
        if src_ver < min_version {
            return Ok(false);
        }

        if !user_dest.exists() {
            std::fs::copy(bundled_src, user_dest)?;
            return Ok(true);
        }

        let mut saved_vocab: Vec<(String, i64, i64)> = Vec::new();
        let dest_ver: i64 = {
            let dest_conn = Connection::open(user_dest)?;
            let ver: i64 = dest_conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap_or(0);
            if ver >= min_version {
                return Ok(false);
            }
            if let Ok(mut stmt) =
                dest_conn.prepare("SELECT lemma, status, seen_count FROM user_vocab")
                && let Ok(rows) = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            {
                for row in rows.flatten() {
                    saved_vocab.push(row);
                }
            }
            ver
        };
        let _ = dest_ver;

        for suffix in ["-wal", "-shm"] {
            let sidecar = std::path::PathBuf::from(format!("{}{suffix}", user_dest.display()));
            let _ = std::fs::remove_file(sidecar);
        }
        std::fs::copy(bundled_src, user_dest)?;

        if !saved_vocab.is_empty() {
            let mut new_conn = Connection::open(user_dest)?;
            let tx = new_conn.transaction()?;
            {
                let mut ins = tx.prepare(
                    "INSERT OR REPLACE INTO user_vocab (lemma, status, seen_count) VALUES (?1, ?2, ?3)",
                )?;
                for (lemma, status, seen) in saved_vocab {
                    let _ = ins.execute(params![lemma, status, seen]);
                }
            }
            tx.commit()?;
        }

        Ok(true)
    }

    /// Computes sentence coverage and i+1 status.
    pub fn score_sentence(&self, tokens: &[JpToken]) -> SentenceScore {
        let mut content_words = 0usize;
        let mut known_words = 0usize;
        let mut unknown_words = Vec::new();

        for tok in tokens {
            if !tok.pos.is_content_word() {
                continue;
            }
            content_words += 1;
            let status = self.word_status(&tok.base_form);
            if status.counts_as_known() || status == WordStatus::Learning {
                known_words += 1;
            } else if !unknown_words.contains(&tok.base_form) {
                unknown_words.push(tok.base_form.clone());
            }
        }

        let is_i_plus_one = content_words >= 2 && unknown_words.len() == 1;
        SentenceScore {
            content_words,
            known_words,
            unknown_words,
            is_i_plus_one,
        }
    }

    /// Streams all available `jmdict-simplified` JSON files from `dict_dir`
    /// (`eng`, `fre`, `spa`, `ger`, `rus`, plus `kanjidic2-all.json`).
    pub fn import_jmdict_multilang(&mut self, dict_dir: &Path) -> Result<(usize, usize)> {
        self.import_jmdict_and_kanjidic(
            &dict_dir.join("jmdict-fre.json"),
            &dict_dir.join("jmdict-eng.json"),
            &dict_dir.join("kanjidic2-all.json"),
        )
    }

    /// Streams `jmdict-fre.json`, `jmdict-eng.json`, `kanjidic2-all.json`, and any optional
    /// sibling language files (`jmdict-spa.json`, `jmdict-ger.json`, `jmdict-rus.json`).
    pub fn import_jmdict_and_kanjidic(
        &mut self,
        fre_json_path: &Path,
        eng_json_path: &Path,
        kanji_json_path: &Path,
    ) -> Result<(usize, usize)> {
        let mut fre_map: HashMap<String, Vec<DictSense>> = HashMap::new();
        if fre_json_path.exists() {
            stream_jmdict_lines(fre_json_path, |w| {
                let senses = extract_senses(&w.sense);
                if !senses.is_empty() {
                    fre_map.insert(w.id, senses);
                }
            })?;
        }

        let dict_dir = eng_json_path
            .parent()
            .or_else(|| fre_json_path.parent())
            .unwrap_or_else(|| Path::new("."));

        let mut other_maps: Vec<(&'static str, HashMap<String, Vec<DictSense>>)> = Vec::new();
        for (code, fname) in [
            ("es", "jmdict-spa.json"),
            ("de", "jmdict-ger.json"),
            ("ru", "jmdict-rus.json"),
        ] {
            let p = dict_dir.join(fname);
            if p.exists() {
                let mut m: HashMap<String, Vec<DictSense>> = HashMap::new();
                stream_jmdict_lines(&p, |w| {
                    let senses = extract_senses(&w.sense);
                    if !senses.is_empty() {
                        m.insert(w.id, senses);
                    }
                })?;
                other_maps.push((code, m));
            }
        }

        self.conn.execute_batch(
            "
            PRAGMA synchronous = OFF;
            DROP INDEX IF EXISTS idx_jmdict_terms_term;
            DELETE FROM jmdict_entries;
            DELETE FROM jmdict_terms;
            DELETE FROM kanji_entries;
            ",
        )?;

        let mut word_count = 0usize;
        let mut kanji_count = 0usize;

        {
            let tx = self.conn.transaction()?;
            {
                let mut ins_entry = tx.prepare(
                    "INSERT OR REPLACE INTO jmdict_entries
                     (seq_id, headword, reading, is_common, pos_summary, senses_fr, senses_en, senses_other)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )?;
                let mut ins_term = tx.prepare(
                    "INSERT INTO jmdict_terms (term, seq_id, is_primary) VALUES (?1, ?2, ?3)",
                )?;

                let primary_source = if eng_json_path.exists() {
                    eng_json_path
                } else {
                    fre_json_path
                };

                stream_jmdict_lines(primary_source, |w| {
                    let headword = w
                        .kanji
                        .first()
                        .map(|k| k.text.clone())
                        .or_else(|| w.kana.first().map(|k| k.text.clone()))
                        .unwrap_or_default();
                    if headword.is_empty() {
                        return;
                    }
                    let reading = w
                        .kana
                        .first()
                        .map(|k| k.text.clone())
                        .unwrap_or_else(|| headword.clone());

                    let is_common =
                        w.kanji.iter().any(|k| k.common) || w.kana.iter().any(|k| k.common);

                    let senses_en = if eng_json_path.exists() {
                        extract_senses(&w.sense)
                    } else {
                        Vec::new()
                    };
                    let senses_fr = fre_map.remove(&w.id).unwrap_or_default();

                    let mut other_obj: HashMap<&'static str, Vec<DictSense>> = HashMap::new();
                    for (code, map) in &mut other_maps {
                        if let Some(s) = map.remove(&w.id)
                            && !s.is_empty()
                        {
                            other_obj.insert(*code, s);
                        }
                    }

                    let pos_summary = w
                        .sense
                        .first()
                        .map(|s| humanize_pos(&s.part_of_speech))
                        .unwrap_or_default();

                    let fr_json =
                        serde_json::to_string(&senses_fr).unwrap_or_else(|_| "[]".into());
                    let en_json =
                        serde_json::to_string(&senses_en).unwrap_or_else(|_| "[]".into());
                    let other_json = if other_obj.is_empty() {
                        "{}".to_string()
                    } else {
                        serde_json::to_string(&other_obj).unwrap_or_else(|_| "{}".into())
                    };

                    let _ = ins_entry.execute(params![
                        w.id,
                        headword,
                        reading,
                        i64::from(is_common),
                        pos_summary,
                        fr_json,
                        en_json,
                        other_json,
                    ]);

                    let mut added_terms = HashSet::new();
                    for (idx, k) in w.kanji.iter().enumerate() {
                        if added_terms.insert(k.text.clone()) {
                            let _ = ins_term.execute(params![k.text, w.id, i64::from(idx == 0)]);
                        }
                    }
                    for (idx, k) in w.kana.iter().enumerate() {
                        if added_terms.insert(k.text.clone()) {
                            let is_prim = w.kanji.is_empty() && idx == 0;
                            let _ = ins_term.execute(params![k.text, w.id, i64::from(is_prim)]);
                        }
                    }
                    word_count += 1;
                })?;

                // Import KANJIDIC2
                if kanji_json_path.exists() {
                    let mut ins_kanji = tx.prepare(
                        "INSERT OR REPLACE INTO kanji_entries
                         (literal, on_readings, kun_readings, meanings_fr, meanings_en, meanings_es, strokes, jlpt, frequency)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    )?;

                    stream_kanjidic_lines(kanji_json_path, |ch| {
                        let mut on_r = Vec::new();
                        let mut kun_r = Vec::new();
                        let mut m_fr = Vec::new();
                        let mut m_en = Vec::new();
                        let mut m_es = Vec::new();

                        if let Some(rm) = ch.reading_meaning {
                            for g in rm.groups {
                                for r in g.readings {
                                    if r.r_type == "ja_on" {
                                        on_r.push(r.value);
                                    } else if r.r_type == "ja_kun" {
                                        kun_r.push(r.value);
                                    }
                                }
                                for m in g.meanings {
                                    match m.lang.as_str() {
                                        "fr" => m_fr.push(m.value),
                                        "en" => m_en.push(m.value),
                                        "es" => m_es.push(m.value),
                                        _ => {}
                                    }
                                }
                            }
                        }

                        let strokes = ch.misc.stroke_counts.first().copied();
                        let _ = ins_kanji.execute(params![
                            ch.literal,
                            serde_json::to_string(&on_r).unwrap_or_else(|_| "[]".into()),
                            serde_json::to_string(&kun_r).unwrap_or_else(|_| "[]".into()),
                            serde_json::to_string(&m_fr).unwrap_or_else(|_| "[]".into()),
                            serde_json::to_string(&m_en).unwrap_or_else(|_| "[]".into()),
                            serde_json::to_string(&m_es).unwrap_or_else(|_| "[]".into()),
                            strokes,
                            ch.misc.jlpt_level,
                            ch.misc.frequency,
                        ]);
                        kanji_count += 1;
                    })?;
                }
            }
            tx.commit()?;
        }

        self.conn.execute_batch(
            "
            CREATE INDEX IF NOT EXISTS idx_jmdict_terms_term ON jmdict_terms(term);
            PRAGMA synchronous = NORMAL;
            PRAGMA user_version = 2;
            ",
        )?;

        Ok((word_count, kanji_count))
    }
}

// Streaming deserialization structs for `jmdict-simplified`
#[derive(Deserialize)]
struct RawJmWord {
    id: String,
    #[serde(default)]
    kanji: Vec<RawJmText>,
    #[serde(default)]
    kana: Vec<RawJmText>,
    #[serde(default)]
    sense: Vec<RawJmSense>,
}

#[derive(Deserialize)]
struct RawJmText {
    #[serde(default)]
    common: bool,
    text: String,
}

#[derive(Deserialize)]
struct RawJmSense {
    #[serde(rename = "partOfSpeech", default)]
    part_of_speech: Vec<String>,
    #[serde(default)]
    gloss: Vec<RawJmGloss>,
}

#[derive(Deserialize)]
struct RawJmGloss {
    text: String,
}

#[derive(Deserialize)]
struct RawKanjiChar {
    literal: String,
    misc: RawKanjiMisc,
    #[serde(rename = "readingMeaning")]
    reading_meaning: Option<RawKanjiRm>,
}

#[derive(Deserialize)]
struct RawKanjiMisc {
    #[serde(rename = "strokeCounts", default)]
    stroke_counts: Vec<u32>,
    frequency: Option<u32>,
    #[serde(rename = "jlptLevel")]
    jlpt_level: Option<u32>,
}

#[derive(Deserialize)]
struct RawKanjiRm {
    #[serde(default)]
    groups: Vec<RawKanjiGroup>,
}

#[derive(Deserialize)]
struct RawKanjiGroup {
    #[serde(default)]
    readings: Vec<RawKanjiReading>,
    #[serde(default)]
    meanings: Vec<RawKanjiMeaning>,
}

#[derive(Deserialize)]
struct RawKanjiReading {
    #[serde(rename = "type")]
    r_type: String,
    value: String,
}

#[derive(Deserialize)]
struct RawKanjiMeaning {
    lang: String,
    value: String,
}

fn stream_jmdict_lines(path: &Path, mut on_word: impl FnMut(RawJmWord)) -> Result<()> {
    let f = File::open(path).with_context(|| format!("Failed to open {:?}", path))?;
    let reader = BufReader::with_capacity(256 * 1024, f);
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim().trim_end_matches(',');
        if !trimmed.starts_with("{\"id\":") {
            continue;
        }
        if let Ok(word) = serde_json::from_str::<RawJmWord>(trimmed) {
            on_word(word);
        }
    }
    Ok(())
}

fn stream_kanjidic_lines(path: &Path, mut on_char: impl FnMut(RawKanjiChar)) -> Result<()> {
    let f = File::open(path).with_context(|| format!("Failed to open {:?}", path))?;
    let reader = BufReader::with_capacity(256 * 1024, f);
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim().trim_end_matches(',');
        if !trimmed.starts_with("{\"literal\":") {
            continue;
        }
        if let Ok(ch) = serde_json::from_str::<RawKanjiChar>(trimmed) {
            on_char(ch);
        }
    }
    Ok(())
}

fn extract_senses(raw_senses: &[RawJmSense]) -> Vec<DictSense> {
    raw_senses
        .iter()
        .filter_map(|s| {
            let glosses: Vec<String> = s
                .gloss
                .iter()
                .map(|g| g.text.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            if glosses.is_empty() {
                None
            } else {
                Some(DictSense {
                    pos: s.part_of_speech.iter().map(|p| map_pos_tag(p)).collect(),
                    glosses,
                })
            }
        })
        .collect()
}

fn humanize_pos(tags: &[String]) -> String {
    let mut out = Vec::new();
    for t in tags.iter().take(3) {
        let mapped = map_pos_tag(t);
        if !out.contains(&mapped) {
            out.push(mapped);
        }
    }
    out.join(" · ")
}

fn map_pos_tag(tag: &str) -> String {
    match tag {
        "n" => "Noun",
        "pn" => "Pronoun",
        "v1" | "v1-s" => "Ichidan verb",
        "vk" => "Kuru verb",
        "vs" | "vs-i" | "vs-s" => "Suru verb",
        t if t.starts_with("v5") => "Godan verb",
        "vi" => "Intrans.",
        "vt" => "Trans.",
        "adj-i" | "adj-ix" => "i-adj",
        "adj-na" => "na-adj",
        "adj-no" => "no-adj",
        "adv" | "adv-to" => "Adverb",
        "exp" => "Expression",
        "int" => "Interjection",
        "prt" => "Particle",
        "conj" => "Conjunction",
        "suf" | "n-suf" => "Suffix",
        "pref" | "n-pref" => "Prefix",
        "ctr" => "Counter",
        "on-mim" => "Onomatopoeia",
        other => other,
    }
    .to_string()
}

/// Parses Kanjium Pitch Accent numbers (e.g. `"(動)2,0"` -> `[2, 0]`).
pub fn parse_pitch_numbers(raw: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let cleaned = part
            .rsplit_once(')')
            .or_else(|| part.rsplit_once('）'))
            .map(|(_, right)| right)
            .unwrap_or(part);
        let digits: String = cleaned.chars().filter(|c| c.is_ascii_digit()).collect();
        if let Ok(num) = digits.parse::<u8>()
            && !out.contains(&num)
        {
            out.push(num);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Dictionary-driven re-segmentation (Yomitan-style longest match)
// ---------------------------------------------------------------------------------------------

/// Longest run of tokens that may be fused into one dictionary word.
const MAX_MERGE_TOKENS: usize = 6;
/// Expressive tail characters stretched onto a word in speech: でもっ, でもぉ, でもー…
const EXPRESSIVE_TAIL: [char; 8] = ['っ', 'ッ', 'ぁ', 'ぃ', 'ぅ', 'ぇ', 'ぉ', 'ー'];

struct TermInfo {
    is_common: bool,
    pos_summary: String,
}

fn pos_from_summary(summary: &str, fallback: crate::tokenizer::PartOfSpeech) -> crate::tokenizer::PartOfSpeech {
    use crate::tokenizer::PartOfSpeech as P;
    let s = summary.to_lowercase();
    if s.contains("conjunction") {
        P::Conjunction
    } else if s.contains("interjection") {
        P::Interjection
    } else if s.contains("verb") {
        P::Verb
    } else if s.contains("i-adj") || s.contains("adjective") {
        P::Adjective
    } else if s.contains("adverb") {
        P::Adverb
    } else if s.contains("noun") {
        P::Noun
    } else {
        fallback
    }
}

impl JpDatabase {
    fn term_infos(&self, term: &str) -> Vec<TermInfo> {
        let Ok(mut stmt) = self.conn.prepare_cached(
            "SELECT e.is_common, e.pos_summary
             FROM jmdict_terms t JOIN jmdict_entries e ON e.seq_id = t.seq_id
             WHERE t.term = ?1
             ORDER BY e.is_common DESC, t.is_primary DESC
             LIMIT 4",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![term], |r| {
            Ok(TermInfo {
                is_common: r.get::<_, i64>(0)? != 0,
                pos_summary: r.get(1)?,
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    /// Fuses neighbouring tokens that together form one JMdict word, so that 3–4 kanji
    /// compounds (生徒会長, 自動販売機, 異世界転生…) and kana words IPADIC cuts in pieces
    /// (でも+っ, なん+で+も, どう+でも+いい…) are shown, highlighted and looked up as one unit.
    /// Longest match wins; ambiguous noun+particle pairs (それ+は) are left alone.
    pub fn merge_dictionary_compounds(&self, tokens: Vec<JpToken>) -> Vec<JpToken> {
        use crate::tokenizer::PartOfSpeech as P;

        let mut out: Vec<JpToken> = Vec::with_capacity(tokens.len());
        let mut i = 0;
        while i < tokens.len() {
            let max_len = (tokens.len() - i).min(MAX_MERGE_TOKENS);
            let mut merged: Option<(usize, JpToken)> = None;

            if !matches!(tokens[i].pos, P::Symbol) {
                'spans: for len in (2..=max_len).rev() {
                    let slice = &tokens[i..i + len];
                    if slice.iter().any(|t| matches!(t.pos, P::Symbol) || t.surface.trim().is_empty()) {
                        continue;
                    }
                    let surface: String = slice.iter().map(|t| t.surface.as_str()).collect();
                    let chars = surface.chars().count();
                    if chars > 14 {
                        continue;
                    }

                    // Candidate dictionary forms of the whole span.
                    let mut forms: Vec<String> = vec![surface.clone()];
                    // expressive tail stretched on the word: でもっ → でも
                    let trimmed = surface.trim_end_matches(&EXPRESSIVE_TAIL[..]);
                    if trimmed != surface && trimmed.chars().count() >= 2 {
                        forms.push(trimmed.to_string());
                    }
                    // conjugated ending: 気に入っ+た → 気に入る
                    let last = &slice[len - 1];
                    if matches!(last.pos, P::Verb | P::Adjective | P::Auxiliary) && len >= 2 {
                        let stem: String = slice[..len - 1].iter().map(|t| t.surface.as_str()).collect();
                        forms.push(format!("{stem}{}", last.base_form));
                    }

                    let pure_content = slice
                        .iter()
                        .all(|t| matches!(t.pos, P::Noun | P::Prefix | P::Other | P::Adverb));
                    // noun/pronoun + a single case particle: keep the two words apart
                    let noun_particle = len == 2
                        && matches!(slice[0].pos, P::Noun | P::Adverb | P::Adjective)
                        && matches!(slice[1].pos, P::Particle)
                        && slice[1].surface.chars().count() == 1;

                    for form in forms {
                        for info in self.term_infos(&form) {
                            let accepted = if pure_content {
                                chars >= 3 || info.is_common
                            } else if noun_particle {
                                false
                            } else {
                                // mixed spans (particles, verbs, auxiliaries): only real lexical
                                // units — conjunctions, adverbs, interjections, set expressions,
                                // verbs / adjectives — and only if common or long enough
                                let p = info.pos_summary.to_lowercase();
                                let lexical = ["conjunction", "adverb", "interjection", "expression", "verb", "adj"]
                                    .iter()
                                    .any(|k| p.contains(k));
                                lexical && (info.is_common || chars >= 4)
                            };
                            if !accepted {
                                continue;
                            }

                            let mut tok = slice[0].clone();
                            tok.surface = surface.clone();
                            tok.base_form = form.clone();
                            tok.reading_hira = slice.iter().map(|t| t.reading_hira.as_str()).collect();
                            tok.pos = pos_from_summary(&info.pos_summary, tok.pos);
                            tok.pos_detail = format!("JMdict・{}", info.pos_summary);
                            tok.ruby_spans = slice.iter().flat_map(|t| t.ruby_spans.clone()).collect();
                            tok.parts = slice.to_vec();
                            merged = Some((len, tok));
                            break 'spans;
                        }
                    }
                }
            }

            match merged {
                Some((len, tok)) => {
                    out.push(tok);
                    i += len;
                }
                None => {
                    out.push(tokens[i].clone());
                    i += 1;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::JpTokenizer;

    fn seed_test_entry(
        db: &JpDatabase,
        seq_id: &str,
        headword: &str,
        reading: &str,
        en: &str,
        fr: Option<&str>,
        es: Option<&str>,
        de: Option<&str>,
        ru: Option<&str>,
    ) {
        let en_json = serde_json::to_string(&vec![DictSense {
            pos: vec!["Noun".into()],
            glosses: vec![en.into()],
        }])
        .unwrap();
        let fr_json = if let Some(f) = fr {
            serde_json::to_string(&vec![DictSense {
                pos: vec!["Nom".into()],
                glosses: vec![f.into()],
            }])
            .unwrap()
        } else {
            "[]".into()
        };
        let mut other_map: HashMap<String, Vec<DictSense>> = HashMap::new();
        for (code, val) in [("es", es), ("de", de), ("ru", ru)] {
            if let Some(v) = val {
                other_map.insert(
                    code.into(),
                    vec![DictSense {
                        pos: vec![],
                        glosses: vec![v.into()],
                    }],
                );
            }
        }
        let other_json = serde_json::to_string(&other_map).unwrap();
        db.conn
            .execute(
                "INSERT INTO jmdict_entries (seq_id, headword, reading, is_common, pos_summary, senses_fr, senses_en, senses_other)
                 VALUES (?1, ?2, ?3, 1, 'Noun', ?4, ?5, ?6)",
                params![seq_id, headword, reading, fr_json, en_json, other_json],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO jmdict_terms (term, seq_id, is_primary) VALUES (?1, ?2, 1)",
                params![headword, seq_id],
            )
            .unwrap();
        if reading != headword {
            db.conn
                .execute(
                    "INSERT INTO jmdict_terms (term, seq_id, is_primary) VALUES (?1, ?2, 0)",
                    params![reading, seq_id],
                )
                .unwrap();
        }
    }

    #[test]
    fn test_parse_pitch_numbers() {
        assert_eq!(parse_pitch_numbers("(動)2,0"), vec![2, 0]);
        assert_eq!(parse_pitch_numbers("0, 3"), vec![0, 3]);
        assert_eq!(parse_pitch_numbers("1"), vec![1]);
    }

    #[test]
    fn test_sync_anki_known_and_learning() {
        let mut db = JpDatabase::open_in_memory().unwrap();
        db.set_word_status("魔法", WordStatus::Mastered).unwrap();
        let (k, l) = db
            .sync_anki_known_and_learning(
                &["魔法".into(), "世界".into()],
                &["冒険".into(), "世界".into()],
            )
            .unwrap();
        assert_eq!(k, 2);
        assert_eq!(l, 2);
        assert_eq!(db.word_status("魔法"), WordStatus::Mastered);
        assert_eq!(db.word_status("世界"), WordStatus::Known);
        assert_eq!(db.word_status("冒険"), WordStatus::Learning);
    }

    #[test]
    fn test_lookup_slang_deconjugation_and_suru_boost() {
        let db = JpDatabase::open_in_memory().unwrap();
        seed_test_entry(&db, "1", "食べる", "たべる", "to eat", Some("manger"), None, None, None);
        seed_test_entry(&db, "2", "凄い", "すごい", "amazing", Some("incroyable"), None, None, None);
        seed_test_entry(&db, "3", "分かる", "わかる", "to understand", None, None, None, None);
        seed_test_entry(&db, "4", "死ぬ", "しぬ", "to die", None, None, None, None);
        seed_test_entry(&db, "5", "見る", "みる", "to see", None, None, None, None);
        seed_test_entry(&db, "6", "置く", "おく", "to put", None, None, None, None);
        seed_test_entry(&db, "7", "勉強", "べんきょう", "study", Some("étude"), None, None, None);

        let tok = JpTokenizer::new().unwrap();

        for (sentence, surface_sub, expected_head) in [
            ("これ食べちゃったよ", "食べ", "食べる"),
            ("マジすげぇ！", "すげ", "凄い"),
            ("全然わかんない", "わかん", "分かる"),
            ("あいつ死んじゃった", "死ん", "死ぬ"),
            ("もう見れない", "見れ", "見る"),
            ("そこに置いといて", "置い", "置く"),
        ] {
            let tokens = tok.tokenize(sentence).unwrap();
            let idx = tokens
                .iter()
                .position(|t| t.surface.contains(surface_sub))
                .expect(sentence);
            let res = db.lookup_at_token_lang(&tokens, idx, DictLanguage::French).unwrap();
            assert!(
                res.iter().any(|e| e.expression == expected_head),
                "Expected {expected_head} for {sentence}, got {:?}",
                res.iter().map(|e| &e.expression).collect::<Vec<_>>()
            );
        }

        // Hovering `している` after `勉強` must surface `勉強` immediately
        let tokens = tok.tokenize("毎日勉強している").unwrap();
        let suru_idx = tokens
            .iter()
            .position(|t| t.base_form == "する")
            .unwrap();
        let res = db
            .lookup_at_token_lang(&tokens, suru_idx, DictLanguage::English)
            .unwrap();
        assert_eq!(res.first().map(|e| e.expression.as_str()), Some("勉強"));
    }

    #[test]
    fn test_multilang_dict_lookup_and_fallback() {
        let db = JpDatabase::open_in_memory().unwrap();
        seed_test_entry(
            &db,
            "10",
            "世界",
            "せかい",
            "world",
            Some("monde"),
            Some("mundo"),
            Some("Welt"),
            Some("мир"),
        );
        seed_test_entry(&db, "11", "呪文", "じゅもん", "spell; incantation", None, None, None, None);

        let tok = JpTokenizer::new().unwrap();
        let tokens = tok.tokenize("世界と呪文").unwrap();

        let entries_world = db.lookup_at_token_lang(&tokens, 0, DictLanguage::Spanish).unwrap();
        let e = &entries_world[0];
        assert_eq!(e.senses_for(DictLanguage::English).0[0].glosses[0], "world");
        assert_eq!(e.senses_for(DictLanguage::French).0[0].glosses[0], "monde");
        assert_eq!(e.senses_for(DictLanguage::Spanish).0[0].glosses[0], "mundo");
        assert_eq!(e.senses_for(DictLanguage::German).0[0].glosses[0], "Welt");
        assert_eq!(e.senses_for(DictLanguage::Russian).0[0].glosses[0], "мир");
        assert!(!e.senses_for(DictLanguage::German).1);

        // Missing German translation should cleanly fall back to English (`is_fallback == true`)
        let entries_spell = db.lookup_at_token_lang(&tokens, 2, DictLanguage::German).unwrap();
        let (senses, fallback) = entries_spell[0].senses_for(DictLanguage::German);
        assert!(fallback);
        assert_eq!(senses[0].glosses[0], "spell; incantation");
    }

    // ---- dictionary-driven merging (fake tokens + mini in-memory dictionary) ----

    fn tok(surface: &str, pos: crate::tokenizer::PartOfSpeech) -> JpToken {
        JpToken {
            surface: surface.into(),
            base_form: surface.into(),
            reading_hira: surface.into(),
            pos,
            pos_detail: String::new(),
            ruby_spans: Vec::new(),
            parts: Vec::new(),
        }
    }

    fn seed_pos(db: &JpDatabase, seq: &str, term: &str, common: i64, pos: &str) {
        db.conn
            .execute(
                "INSERT INTO jmdict_entries (seq_id, headword, reading, is_common, pos_summary, senses_fr, senses_en, senses_other)
                 VALUES (?1, ?2, ?2, ?3, ?4, '[]', '[]', '{}')",
                params![seq, term, common, pos],
            )
            .unwrap();
        db.conn
            .execute("INSERT INTO jmdict_terms (term, seq_id, is_primary) VALUES (?1, ?2, 1)", params![term, seq])
            .unwrap();
    }

    #[test]
    fn merges_kanji_compounds_and_kana_words() {
        use crate::tokenizer::PartOfSpeech as P;
        let db = JpDatabase::open_in_memory().unwrap();
        seed_pos(&db, "1", "生徒会長", 0, "Noun");
        seed_pos(&db, "2", "自動販売機", 1, "Noun");
        seed_pos(&db, "3", "でも", 1, "Conjunction");
        seed_pos(&db, "4", "なんでも", 1, "Expression");
        seed_pos(&db, "5", "それは", 0, "Adverb");

        // 3-4 kanji compounds cut into pieces by IPADIC
        let t = db.merge_dictionary_compounds(vec![tok("生徒", P::Noun), tok("会長", P::Noun), tok("が", P::Particle)]);
        assert_eq!(t.iter().map(|x| x.surface.as_str()).collect::<Vec<_>>(), ["生徒会長", "が"]);
        assert_eq!(t[0].parts.len(), 2);
        let t = db.merge_dictionary_compounds(vec![tok("自動", P::Noun), tok("販売", P::Noun), tok("機", P::Noun)]);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].surface, "自動販売機");

        // hiragana word split in two: で + も
        let t = db.merge_dictionary_compounds(vec![tok("で", P::Conjunction), tok("も", P::Particle)]);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].surface, "でも");
        assert_eq!(t[0].pos, P::Conjunction);

        // stretched speech: でも + っ → でもっ (dictionary form でも)
        let t = db.merge_dictionary_compounds(vec![tok("で", P::Conjunction), tok("もっ", P::Verb)]);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].surface, "でもっ");
        assert_eq!(t[0].base_form, "でも");

        // なん + で + も
        let t = db.merge_dictionary_compounds(vec![tok("なん", P::Noun), tok("で", P::Particle), tok("も", P::Particle)]);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].surface, "なんでも");
    }

    #[test]
    fn keeps_noun_plus_particle_apart() {
        use crate::tokenizer::PartOfSpeech as P;
        let db = JpDatabase::open_in_memory().unwrap();
        seed_pos(&db, "5", "それは", 0, "Adverb");
        let t = db.merge_dictionary_compounds(vec![tok("それ", P::Noun), tok("は", P::Particle), tok("大変", P::Noun)]);
        assert_eq!(t.iter().map(|x| x.surface.as_str()).collect::<Vec<_>>(), ["それ", "は", "大変"]);
    }

    #[test]
    fn never_merges_across_punctuation() {
        use crate::tokenizer::PartOfSpeech as P;
        let db = JpDatabase::open_in_memory().unwrap();
        seed_pos(&db, "3", "でも", 1, "Conjunction");
        let t = db.merge_dictionary_compounds(vec![tok("で", P::Particle), tok("、", P::Symbol), tok("も", P::Particle)]);
        assert_eq!(t.len(), 3);
    }
}
