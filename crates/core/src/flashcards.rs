//! Flashcards saved from the dictionary popup. Saving a card is a basic feature (never gated);
//! only the Anki export/import is a Supporter feature (see [`crate::anki`]).

use serde::{Deserialize, Serialize};

use immersion_platform::{id_key, Json};
use serde_json::json;

use crate::error::FeatureResult;
use crate::store::Ctx;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flashcard {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub profile_id: i64,
    pub word: String,
    #[serde(default)]
    pub reading: String,
    #[serde(default)]
    pub meaning: String,
    #[serde(default)]
    pub sentence: String,
    #[serde(default)]
    pub timestamp_secs: f64,
    #[serde(default)]
    pub series: String,
    /// 1 = N1 … 5 = N5.
    #[serde(default)]
    pub jlpt: Option<u8>,
    /// Free tags (e.g. kept from an Anki import).
    #[serde(default)]
    pub tags: Vec<String>,
}

pub struct Flashcards {
    ctx: Ctx,
}

fn doc_of(profile_id: i64, id: i64, c: &Flashcard, created_at: i64) -> Json {
    json!({ "id": id, "profile_id": profile_id, "word": c.word, "reading": c.reading, "meaning": c.meaning, "sentence": c.sentence,
            "timestamp_secs": c.timestamp_secs, "series": c.series, "jlpt": c.jlpt, "tags": c.tags, "created_at": created_at })
}

impl Flashcards {
    pub fn new(ctx: Ctx) -> Self {
        Self { ctx }
    }

    pub async fn add(&self, profile_id: i64, c: &Flashcard) -> FeatureResult<i64> {
        let id = self.ctx.db.next_id("flashcards").await?;
        self.ctx.db.put("flashcards", &format!("{}:{}", id_key(profile_id), id_key(id)), &doc_of(profile_id, id, c, self.ctx.now())).await?;
        Ok(id)
    }

    pub async fn list(&self, profile_id: i64) -> FeatureResult<Vec<Flashcard>> {
        let rows = self.ctx.db.list("flashcards", &format!("{}:", id_key(profile_id))).await?;
        Ok(rows
            .iter()
            .map(|(_, d)| Flashcard {
                id: d["id"].as_i64().unwrap_or(0),
                profile_id: d["profile_id"].as_i64().unwrap_or(0),
                word: d["word"].as_str().unwrap_or("").into(),
                reading: d["reading"].as_str().unwrap_or("").into(),
                meaning: d["meaning"].as_str().unwrap_or("").into(),
                sentence: d["sentence"].as_str().unwrap_or("").into(),
                timestamp_secs: d["timestamp_secs"].as_f64().unwrap_or(0.0),
                series: d["series"].as_str().unwrap_or("").into(),
                jlpt: d["jlpt"].as_i64().map(|v| v as u8),
                tags: d["tags"].as_array().map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect()).unwrap_or_default(),
            })
            .collect())
    }

    /// Removes every card of the profile (used by "restore from backup" flows and tests).
    pub async fn clear(&self, profile_id: i64) -> FeatureResult<()> {
        self.ctx.db.delete_prefix("flashcards", &format!("{}:", id_key(profile_id))).await?;
        Ok(())
    }

    pub async fn delete(&self, profile_id: i64, id: i64) -> FeatureResult<()> {
        self.ctx.db.delete("flashcards", &format!("{}:{}", id_key(profile_id), id_key(id))).await?;
        Ok(())
    }
}
