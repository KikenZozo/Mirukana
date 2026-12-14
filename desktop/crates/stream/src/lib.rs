//! Mirukana streaming backend: AniList catalog → Nyaa torrent sources → librqbit
//! sequential streaming served on a loopback HTTP port that libmpv plays directly
//! (the same idea as Stremio's streaming server, fully embedded).

pub mod catalog;
pub mod engine;
pub mod sources;

pub use catalog::{CatalogAnime, CategoryRow, category_page, fetch_anime_by_id, genre_rows, home_rows, search_anime, trending_anime};
pub use engine::{StreamEngine, StreamInfo, StreamProgress, TorrentSubFile};
pub use sources::{Candidate, SourceKind, StreamPrefs, rank_candidates, search_sources};
