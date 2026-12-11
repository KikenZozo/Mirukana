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
    /// Exact lookup of a dictionary form.
    async fn lookup_exact(&self, term: &str) -> Result<Option<DictEntry>, LexiconError>;

    /// Longest dictionary word starting at character `char_idx` of `text` (up to 12 characters).
    /// An inflected verb or i-adjective is matched through its dictionary form (食べたい → 食べる).
    async fn lookup_at(&self, text: &str, char_idx: usize) -> Result<Option<DictEntry>, LexiconError> {
        let chars: Vec<char> = text.chars().collect();
        if char_idx >= chars.len() {
            return Ok(None);
        }
        let max = (chars.len() - char_idx).min(12);
        for len in (1..=max).rev() {
            let cand: String = chars[char_idx..char_idx + len].iter().collect();
            if let Some(e) = self.lookup_exact(&cand).await? {
                return Ok(Some(e));
            }
            if len >= 2 {
                for base in crate::grammar::deconjugate(&cand) {
                    if let Some(mut e) = self.lookup_exact(&base).await? {
                        if e.pos.split(',').any(|p| p.starts_with('v') || p.starts_with("adj")) {
                            e.matched = cand.clone();
                            return Ok(Some(e));
                        }
                    }
                }
            }
        }
        Ok(None)
    }
}
