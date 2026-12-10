//! Error shared by the supporter features.

use thiserror::Error;

use crate::store::DbError;

#[derive(Debug, Error)]
pub enum FeatureError {
    /// The feature needs an active Supporter licence. The message is machine-readable on purpose:
    /// the UI turns `supporter_feature:<key>` into the locked state.
    #[error("supporter_feature:{0}")]
    Locked(&'static str),
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Lexicon(#[from] crate::lexicon::LexiconError),
}

pub type FeatureResult<T> = Result<T, FeatureError>;
