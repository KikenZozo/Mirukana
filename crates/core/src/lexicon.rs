//! Portable dictionary interface: the data type and the lookup algorithm, independent of how the
//! words are stored (a SQLite file natively; an OPFS/IndexedDB-backed index on the web).

use immersion_platform::SendSync;
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DictEntry {
    pub expression: String,
    pub reading: String,
    pub is_common: bool,
    pub pos: String,
    pub glosses: Vec<String>,
    /// Languages the glosses are written in (JMdict codes), in the order of the senses. Usually one; more when a sense
    /// had no gloss in the preferred language and fell back to another.
    pub langs: Vec<String>,
    /// The part of the text that matched.
    pub matched: String,
}

#[derive(Debug, Error)]
#[error("dictionary error: {0}")]
pub struct LexiconError(pub String);

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait Lexicon: SendSync {
    /// Exact lookup of a dictionary form: the best entry for it.
    async fn lookup_exact(&self, term: &str) -> Result<Option<DictEntry>, LexiconError>;
}
