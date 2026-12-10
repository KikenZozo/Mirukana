//! The imported / installed dictionary: a read-only database (`jmdict_terms`, `jmdict_entries`) opened through
//! a [`StorageBackend`] of its own. The application ships **no** dictionary data. Without a database the feature
//! reports `not installed` and everything else keeps working.

use std::sync::Arc;

use immersion_platform::StorageBackend;

use crate::lexicon::{DictEntry, Lexicon, LexiconError};

pub struct Dictionary {
    db: Arc<dyn StorageBackend>,
}

impl Dictionary {
    /// `Ok(None)` when no dictionary is installed in `db` (no `dict_meta` document).
    pub async fn open(db: Arc<dyn StorageBackend>) -> Result<Option<Dictionary>, LexiconError> {
        let meta = db.get("dict_meta", "info").await.map_err(|e| LexiconError(e.to_string()))?;
        Ok(meta.map(|_| Dictionary { db }))
    }

    fn glosses(json: &str) -> Vec<String> {
        serde_json::from_str::<serde_json::Value>(json)
            .ok()
            .and_then(|v| {
                v.as_array().map(|senses| {
                    senses
                        .iter()
                        .flat_map(|s| s["glosses"].as_array().cloned().unwrap_or_default())
                        .filter_map(|g| g.as_str().map(String::from))
                        .take(6)
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    /// Longest dictionary word starting at character `char_idx` (see [`Lexicon::lookup_at`]).
    pub async fn lookup_at(&self, text: &str, char_idx: usize) -> Result<Option<DictEntry>, LexiconError> {
        Lexicon::lookup_at(self, text, char_idx).await
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Lexicon for Dictionary {
    /// One document per term, holding the best entry for it (common first, then primary form), computed at install time.
    async fn lookup_exact(&self, term: &str) -> Result<Option<DictEntry>, LexiconError> {
        let doc = self.db.get("dict_terms", term).await.map_err(|e| LexiconError(e.to_string()))?;
        Ok(doc.map(|d| DictEntry {
            expression: d["e"].as_str().unwrap_or("").into(),
            reading: d["r"].as_str().unwrap_or("").into(),
            is_common: d["c"].as_bool().unwrap_or(false),
            pos: d["p"].as_str().unwrap_or("").into(),
            glosses: Self::glosses(d["s"].as_str().unwrap_or("[]")),
            matched: term.to_string(),
        }))
    }
}
