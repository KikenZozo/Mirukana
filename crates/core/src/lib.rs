//! # immersion-core
//!
//! The application logic, **independent of any platform**: no SQLite, no HTTP client, no file system, no Tauri.
//! Everything that touches the outside world goes through the traits of `immersion-platform`
//! (re-exported as [`platform`]); native implementations live in `immersion-native` / `immersion-platform`'s `native` feature.
//!
//! * [`store`]: the schema, [`store::Ctx`] (database + clock) — all persistence through `StorageBackend`;
//! * [`addons`]: install / list / query addons (nothing is queried until asked);
//! * [`anilist`]: the legal metadata layer (AniList GraphQL) with a TTL cache;
//! * [`library`]: file-name parsing and matching of already-listed files;
//! * subtitles, Anki/CSV/JSON, stream filters, feature flags, grammar rules, goals, statistics, profiles…
//!
//! First run: no addon, no library item, no network access. `cargo check -p immersion-core --target wasm32-unknown-unknown`
//! passes (CI job `check-wasm`).

pub use immersion_platform as platform;

pub mod addons;
pub mod anilist;
pub mod anki;
pub mod cloud;
pub mod deinflect;
pub mod dict_install;
pub mod dictionary;
pub mod error;
pub mod flags;
pub mod flashcards;
pub mod goals;
pub mod grammar;
pub mod idmap;
pub mod ipc_guard;
pub mod lexicon;
pub mod library;
pub mod profiles;
pub mod stats;
pub mod store;
pub mod subsources;
pub mod stream_filters;
pub mod study;
pub mod translate;

pub use addons::{AddonError, AddonManager, InstalledView};
pub use anilist::{AniMedia, Catalog, CatalogError, JlptEstimate};
pub use library::{parse_filename, LibraryItem, ParsedName, ScanReport};
pub use store::{Ctx, Db, DbError};
