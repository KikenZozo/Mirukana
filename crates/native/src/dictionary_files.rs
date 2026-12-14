//! A user-provided dictionary file in the legacy SQLite layout (`jmdict_terms` + `jmdict_entries`, as built by the
//! Mirukana tools) is converted into the document collections used by the application. (The dictionary the application
//! *downloads* needs no file handling: it is written straight into the application storage by `core`.)

use std::collections::BTreeMap;
use std::path::Path;

use immersion_core::dict_install::{import_jmdict, InstalledDict};
use immersion_platform::StorageBackend;
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};

/// Imports `src` (a SQLite dictionary file) into `db`. Fails, changing nothing, if the file does not look like a dictionary.
/// The legacy layout holds one reading and English glosses per entry: it is rewritten as `jmdict-simplified` words and goes
/// through the same importer as the downloaded dictionary.
pub async fn import_file(src: &Path, db: &dyn StorageBackend) -> Result<InstalledDict, String> {
    let words = {
        let conn = Connection::open_with_flags(src, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| e.to_string())?;
        let has_tables: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('jmdict_terms','jmdict_entries')", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if has_tables < 2 {
            return Err("this file is not a dictionary database (no `jmdict_terms` table)".into());
        }
        let mut st = conn
            .prepare(
                "SELECT e.seq_id, e.headword, e.reading, e.is_common, e.pos_summary, e.senses_en, t.term
                 FROM jmdict_entries e LEFT JOIN jmdict_terms t ON e.seq_id = t.seq_id ORDER BY e.seq_id",
            )
            .map_err(|e| e.to_string())?;
        let mut words: BTreeMap<String, Value> = BTreeMap::new();
        let rows = st
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?, r.get::<_, Option<String>>(6)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (seq, headword, reading, common, pos, senses, term) = row.map_err(|e| e.to_string())?;
            let w = words.entry(seq.clone()).or_insert_with(|| {
                let pos: Vec<&str> = pos.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
                let senses: Vec<Value> = serde_json::from_str::<Vec<Value>>(&senses)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|s| {
                        let gloss: Vec<Value> = s["glosses"].as_array().into_iter().flatten().filter_map(|g| g.as_str()).map(|g| json!({ "lang": "eng", "text": g })).collect();
                        json!({ "partOfSpeech": pos, "gloss": gloss })
                    })
                    .collect();
                let kanji = if headword != reading { vec![json!({ "common": common != 0, "text": headword })] } else { vec![] };
                json!({ "id": seq, "kanji": kanji, "kana": [{ "common": common != 0, "text": reading }], "sense": senses })
            });
            // other written forms listed for the entry
            if let Some(t) = term.filter(|t| *t != reading && *t != headword) {
                if let Some(k) = w["kanji"].as_array_mut() {
                    k.push(json!({ "common": false, "text": t }));
                }
            }
        }
        let list: Vec<Value> = words.into_values().collect();
        serde_json::to_vec(&json!({ "version": "legacy", "words": list })).map_err(|e| e.to_string())?
    };
    import_jmdict(&words[..], db, "personnalisé", "—").await.map_err(|e| e.to_string())
}
