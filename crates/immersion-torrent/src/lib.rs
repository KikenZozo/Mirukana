//! Local torrent streaming engine.
//!
//! A [`TorrentSession`] wraps a `librqbit` session **and** a small loopback HTTP server (see [`server`]):
//! `GET /torrents/{hash}/stream/{file}` blocks until the needed pieces are there and answers `Range` requests.
//! The player simply opens the URL returned by [`TorrentSession::get_stream_url`]; no video byte goes through the IPC
//! and nothing is proxied: the data comes from the swarm and is served from this machine.
//!
//! Network rule: **creating a session is what starts the network activity** (DHT, peers). The host must therefore
//! create it lazily, when the user opens a hash source, never at start-up.

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use librqbit::api::TorrentIdOrHash;
use librqbit::dht::Id20;
use librqbit::{Api, AddTorrent, AddTorrentOptions, Session, SessionOptions};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

mod server;

/// How long we wait for the swarm to hand over the torrent metadata (`librqbit` itself waits forever).
pub const METADATA_TIMEOUT: Duration = Duration::from_secs(60);

/// What can go wrong. `librqbit` reports its failures as `anyhow::Error` (there is no `librqbit::Error` type in 8.x).
#[derive(Debug, thiserror::Error)]
pub enum TorrentError {
    #[error("torrent engine: {0:#}")]
    Librqbit(#[from] anyhow::Error),
    #[error("torrent not found")]
    NotFound,
    #[error("invalid info-hash (expected 40 hexadecimal characters)")]
    InvalidInfoHash,
    #[error("no peer answered with the torrent metadata in time")]
    MetadataTimeout,
    #[error("the torrent has no file number {0}")]
    InvalidFile(usize),
    #[error("the torrent contains no file")]
    EmptyTorrent,
}

/// Engine settings. The default is what the application uses.
#[derive(Debug, Clone, Default)]
pub struct TorrentConfig {
    /// No DHT lookups (tests, or a user who wants trackers only).
    pub disable_dht: bool,
    /// Port range to accept incoming peer connections on. `None` (default): outgoing connections only.
    pub listen_port_range: Option<Range<u16>>,
    /// Peers every torrent starts with, on top of DHT and trackers (tests, LAN).
    pub initial_peers: Vec<SocketAddr>,
}

pub struct TorrentSession {
    session: Arc<Session>,
    http_addr: SocketAddr,
    server: JoinHandle<()>,
    initial_peers: Vec<SocketAddr>,
}

/// Validates an info-hash coming from an addon (it is untrusted text) and returns it in lowercase.
pub fn normalize_info_hash(info_hash: &str) -> Result<String, TorrentError> {
    let h = info_hash.trim();
    if h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(h.to_ascii_lowercase())
    } else {
        Err(TorrentError::InvalidInfoHash)
    }
}

/// `magnet:?xt=urn:btih:{hash}`. The hash is validated first, so an addon cannot smuggle other magnet parameters.
pub fn magnet_uri(info_hash: &str) -> Result<String, TorrentError> {
    Ok(format!("magnet:?xt=urn:btih:{}", normalize_info_hash(info_hash)?))
}

impl TorrentSession {
    /// Starts the engine with the default settings. Downloaded pieces are written under `download_dir`.
    pub async fn new(download_dir: PathBuf) -> Result<Self, TorrentError> {
        Self::with_config(download_dir, TorrentConfig::default()).await
    }

    /// Starts the engine, then the local HTTP server (loopback only, free port chosen by the OS, one
    /// read-only route: nothing can be added, paused or deleted through it, and requests with a foreign `Host` are refused).
    pub async fn with_config(download_dir: PathBuf, config: TorrentConfig) -> Result<Self, TorrentError> {
        let opts = SessionOptions {
            disable_dht: config.disable_dht,
            // Nothing is written outside `download_dir`, and nothing is restored at the next launch.
            disable_dht_persistence: true,
            persistence: None,
            listen_port_range: config.listen_port_range,
            ..Default::default()
        };
        let session = Session::new_with_opts(download_dir, opts).await?;

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.map_err(anyhow::Error::from)?;
        let http_addr = listener.local_addr().map_err(anyhow::Error::from)?;
        let state = Arc::new(server::ServerState { session: session.clone(), api: Api::new(session.clone(), None), addr: http_addr });
        let app = server::router(state);
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self { session, http_addr, server, initial_peers: config.initial_peers })
    }

    /// Where the local streaming server listens.
    pub fn http_addr(&self) -> SocketAddr {
        self.http_addr
    }

    /// Adds a magnet link and returns the info-hash (40 lowercase hex characters) that identifies the torrent.
    ///
    /// The torrent is added **paused**: it is resolved (metadata fetched from the swarm, [`METADATA_TIMEOUT`]) but no piece
    /// is requested until [`get_stream_url`](Self::get_stream_url) has chosen the file to play. Without that, a season
    /// pack would download every episode. Adding the same magnet twice returns the same hash.
    pub async fn add_magnet(&self, magnet: &str) -> Result<String, TorrentError> {
        let opts = AddTorrentOptions {
            paused: true,
            initial_peers: (!self.initial_peers.is_empty()).then(|| self.initial_peers.clone()),
            ..Default::default()
        };
        let added = tokio::time::timeout(METADATA_TIMEOUT, self.session.add_torrent(AddTorrent::from_url(magnet), Some(opts)))
            .await
            .map_err(|_| TorrentError::MetadataTimeout)??;
        let handle = added.into_handle().ok_or(TorrentError::NotFound)?;
        Ok(handle.info_hash().as_string())
    }

    /// Selects the file to play, starts downloading **that file only**, and returns the URL of its stream:
    /// `http://127.0.0.1:{port}/torrents/{hash}/stream/{file}`.
    ///
    /// `file_idx` is the addon's `fileIdx`; when absent the **largest** file is played (Stremio convention).
    /// `torrent_id` is the info-hash returned by [`add_magnet`](Self::add_magnet).
    pub async fn get_stream_url(&self, torrent_id: &str, file_idx: Option<usize>) -> Result<String, TorrentError> {
        let hash = normalize_info_hash(torrent_id)?;
        let id = hash.parse::<Id20>().map_err(TorrentError::Librqbit)?;
        let handle = self.session.get(TorrentIdOrHash::Hash(id)).ok_or(TorrentError::NotFound)?;

        let sizes = handle.with_metadata(|m| m.file_infos.iter().map(|f| f.len).collect::<Vec<u64>>())?;
        let idx = match file_idx {
            Some(i) if i < sizes.len() => i,
            Some(i) => return Err(TorrentError::InvalidFile(i)),
            None => largest_file(&sizes).ok_or(TorrentError::EmptyTorrent)?,
        };

        // `update_only_files` refuses a torrent that is still checking the files already on disk.
        handle.wait_until_initialized().await?;
        self.session.update_only_files(&handle, &HashSet::from([idx])).await?;
        if handle.is_paused() {
            self.session.unpause(&handle).await?;
        }
        Ok(format!("http://{}/torrents/{}/stream/{}", self.http_addr, hash, idx))
    }

    /// Bytes downloaded so far for each file of the torrent (same order as the torrent's file list).
    pub fn file_progress(&self, torrent_id: &str) -> Result<Vec<u64>, TorrentError> {
        let id = normalize_info_hash(torrent_id)?.parse::<Id20>().map_err(TorrentError::Librqbit)?;
        let handle = self.session.get(TorrentIdOrHash::Hash(id)).ok_or(TorrentError::NotFound)?;
        Ok(handle.stats().file_progress)
    }

    /// Stops the engine and the local server.
    pub async fn shutdown(&self) {
        self.server.abort();
        self.session.stop().await;
    }
}

impl Drop for TorrentSession {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// Index of the largest file (the first one on a tie); `None` for an empty list.
pub fn largest_file(sizes: &[u64]) -> Option<usize> {
    sizes.iter().enumerate().fold(None, |best: Option<(usize, u64)>, (i, &len)| match best {
        Some((_, b)) if b >= len => best,
        _ => Some((i, len)),
    }).map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_hash_is_validated_and_lowercased() {
        let h = "ABCDEF0123456789abcdef0123456789ABCDEF01";
        assert_eq!(normalize_info_hash(h).unwrap(), h.to_ascii_lowercase());
        assert_eq!(magnet_uri(h).unwrap(), format!("magnet:?xt=urn:btih:{}", h.to_ascii_lowercase()));
        for bad in ["", "abc", &"g".repeat(40), &"a".repeat(41), "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa&tr=http://x"] {
            assert!(matches!(normalize_info_hash(bad), Err(TorrentError::InvalidInfoHash)), "{bad:?}");
        }
    }

    #[test]
    fn largest_file_prefers_the_first_on_a_tie() {
        assert_eq!(largest_file(&[]), None);
        assert_eq!(largest_file(&[5]), Some(0));
        assert_eq!(largest_file(&[1, 9, 3, 9]), Some(1));
    }
}
