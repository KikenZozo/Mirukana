//! # licensing
//!
//! A *voluntary support* system. A supporter key is an Ed25519-signed token that the application
//! verifies **offline**, at every start, with the public key embedded in the binary.
//!
//! Hard rule (see [`features`]): the licence only ever unlocks *advanced or experimental*
//! features. Playback, subtitles (bilingual included), the local library, the metadata catalogue,
//! the dictionary, pitch-preserving slow-down and A-B looping are never gated.

pub mod features;
#[cfg(feature = "native")]
pub mod store;
pub mod token;

pub use features::{Feature, FeatureGate, CORE_FEATURES, SUPPORT_NOTICE_EN, SUPPORT_NOTICE_FR};
#[cfg(feature = "native")]
pub use store::{LicenseStore, StoreError};
#[cfg(feature = "native")]
pub use token::refresh;
pub use token::{
    evaluate, issue, machine_hash, verify, License, LicenseError, LicensePayload, LicenseStatus, Plan,
    KeyPair, GRACE_SECS_MONTHLY, MAX_MACHINES,
};
