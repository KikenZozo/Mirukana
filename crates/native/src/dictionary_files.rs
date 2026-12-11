//! A user-provided dictionary file in the legacy SQLite layout (`jmdict_terms` + `jmdict_entries`, as built by the
//! Mirukana tools) is converted into the document collections used by the application. (The dictionary the application
//! *downloads* needs no file handling: it is written straight into the application storage by `core`.)

use std::collections::HashMap;
use std::path::Path;

use immersion_core::dict_install::InstalledDict;
use immersion_platform::{Json, StorageBackend};
use rusqlite::{Connection, OpenFlags};

/// Imports `src` (a SQLite dictionary file) into `db`. Fails, changing nothing, if the file does not look like a dictionary.
pub async fn import_file(src: &Path, db: &dyn StorageBackend) -> Result<InstalledDict, String> {
    let (items, entries) = {
        let conn = Connection::open_with_flags(src, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| e.to_string())?;
        let has_tables: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('jmdict_terms','jmdict_entries')", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if has_tables < 2 {
            return Err("this file is not a dictionary database (no `jmdict_terms` table)".into());
        }
        let mut st = conn
            .prepare(
                "SELECT t.term, e.headword, e.reading, e.is_common, e.pos_summary, e.senses_en, t.is_primary, e.seq_id
                 FROM jmdict_terms t JOIN jmdict_entries e ON e.seq_id = t.seq_id",
            )
            .map_err(|e| e.to_string())?;
        let mut best: HashMap<String, (u8, Json)> = HashMap::new();
        let mut seqs = std::collections::HashSet::new();
        let rows = st
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?, r.get::<_, i64>(6)?, r.get::<_, String>(7)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (term, e, rd, common, pos, senses, primary, seq) = row.map_err(|e| e.to_string())?;
            let score = u8::from(common != 0) * 2 + u8::from(primary != 0);
            seqs.insert(seq);
            let doc = serde_json::json!({ "e": e, "r": rd, "c": common != 0, "p": pos, "s": senses });
            let slot = best.entry(term).or_insert((score, doc.clone()));
            if score > slot.0 {
                *slot = (score, doc);
            }
        }
        let mut items: Vec<(String, Json)> = best.into_iter().map(|(k, (_, d))| (k, d)).collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        (items, seqs.len())
    };
    let info = InstalledDict { version: "personnalisé".into(), license: "—".into(), entries, languages: vec!["eng".into()] };
    db.delete_prefix("dict_meta", "").await.map_err(|e| e.to_string())?;
    db.delete_prefix("dict_terms", "").await.map_err(|e| e.to_string())?;
    db.put_many("dict_terms", &items).await.map_err(|e| e.to_string())?;
    db.put("dict_meta", "info", &serde_json::to_value(&info).unwrap_or_default()).await.map_err(|e| e.to_string())?;
    Ok(info)
}
