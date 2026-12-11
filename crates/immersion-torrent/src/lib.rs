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

/// Empties `dir` (not `dir` itself) without following symbolic links. The application calls it on **its own** source
/// folder at start-up: whatever a previous run left behind (crash, forced quit) is removed before anything else happens.
pub fn clear_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let path = entry?.path();
        if std::fs::symlink_metadata(&path)?.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// At most this many trackers are used for one source.
pub const MAX_TRACKERS: usize = 12;

/// Trackers out of an addon's `sources` array (`tracker:<url>` entries; `dht:` entries and anything else are ignored).
///
/// The text comes from a third party, so each tracker is parsed and kept only when it is an `udp`, `http` or `https` URL
/// with a host, no credentials, and **not a local one** (`localhost`, loopback, private, link-local or unspecified
/// addresses): an addon must not be able to make the application send requests to the user's own machine or network.
/// Duplicates are dropped and the list is capped at [`MAX_TRACKERS`]. A hostname that *resolves* to a private address
/// is not detected here.
pub fn trackers_from_sources(sources: &[String]) -> Vec<String> {
    use std::net::IpAddr;
    use url::{Host, Url};

    fn is_local(ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local() || v.is_unspecified() || v.is_broadcast() || v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]),
            IpAddr::V6(v) => {
                let seg = v.segments();
                v.is_loopback() || v.is_unspecified() || (seg[0] & 0xfe00) == 0xfc00 || (seg[0] & 0xffc0) == 0xfe80
                    || v.to_ipv4_mapped().is_some_and(|m| is_local(IpAddr::V4(m)))
            }
        }
    }

    let mut out: Vec<String> = Vec::new();
    for entry in sources {
        let Some(raw) = entry.trim().strip_prefix("tracker:") else { continue };
        if raw.len() > 256 {
            continue;
        }
        let Ok(u) = Url::parse(raw) else { continue };
        let host_ok = match u.host() {
            Some(Host::Domain(d)) => {
                let d = d.to_ascii_lowercase();
                d != "localhost" && !d.ends_with(".localhost") && !d.ends_with(".local") && !d.ends_with(".internal")
            }
            Some(Host::Ipv4(ip)) => !is_local(IpAddr::V4(ip)),
            Some(Host::Ipv6(ip)) => !is_local(IpAddr::V6(ip)),
            None => false,
        };
        if matches!(u.scheme(), "udp" | "http" | "https") && host_ok && u.username().is_empty() && u.password().is_none() {
            let t = u.to_string();
            if !out.contains(&t) {
                out.push(t);
            }
        }
        if out.len() == MAX_TRACKERS {
            break;
        }
    }
    out
}

/// Percent-encodes everything but the RFC 3986 unreserved characters (what a magnet's `tr=` value needs).
fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `magnet:?xt=urn:btih:{hash}&tr=…`: like [`magnet_uri`] plus the trackers that [`trackers_from_sources`] accepted.
pub fn magnet_uri_with_sources(info_hash: &str, sources: &[String]) -> Result<String, TorrentError> {
    let mut m = magnet_uri(info_hash)?;
    for t in trackers_from_sources(sources) {
        m.push_str("&tr=");
        m.push_str(&encode_component(&t));
    }
    Ok(m)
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

    /// Stops a source **and deletes everything it downloaded**. Nothing stays on the disk: the data only exists while
    /// the user is watching. Idempotent: a source that is not (or no longer) there is not an error.
    pub async fn forget(&self, torrent_id: &str) -> Result<(), TorrentError> {
        let id = normalize_info_hash(torrent_id)?.parse::<Id20>().map_err(TorrentError::Librqbit)?;
        if self.session.get(TorrentIdOrHash::Hash(id)).is_none() {
            return Ok(());
        }
        self.session.delete(TorrentIdOrHash::Hash(id), true).await?;
        Ok(())
    }

    /// [`forget`](Self::forget) for every source the engine holds (the user left the player).
    pub async fn forget_all(&self) -> Result<(), TorrentError> {
        self.retain_only(None).await
    }

    /// Forgets every source except `keep`: one source at a time is on the disk. The caller opens the new source first and
    /// calls this once it is ready, so the previous one keeps playing until then.
    pub async fn retain_only(&self, keep: Option<&str>) -> Result<(), TorrentError> {
        let keep = keep.map(normalize_info_hash).transpose()?;
        let all: Vec<String> = self.session.with_torrents(|it| it.map(|(_, t)| t.info_hash().as_string()).collect());
        for h in all.into_iter().filter(|h| Some(h) != keep.as_ref()) {
            self.forget(&h).await?;
        }
        Ok(())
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
    fn trackers_come_from_tracker_entries_only_and_are_filtered() {
        let src = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let ok = trackers_from_sources(&src(&[
            "tracker:udp://tracker.example:1337/announce",
            "dht:0123456789abcdef0123456789abcdef01234567",
            "tracker:https://t.example/announce?x=1",
            "tracker:udp://tracker.example:1337/announce", // duplicate
            "tracker:http://8.8.8.8:80/a",
            "tracker:udp://[2606:4700::1111]:6969/a",
        ]));
        assert_eq!(ok, ["udp://tracker.example:1337/announce", "https://t.example/announce?x=1", "http://8.8.8.8/a", "udp://[2606:4700::1111]:6969/a"]);

        for bad in [
            "tracker:udp://localhost:80/a", "tracker:http://127.0.0.1:8080/a", "tracker:http://10.0.0.5/a", "tracker:http://192.168.1.1/a",
            "tracker:http://169.254.169.254/latest/meta-data", "tracker:http://100.64.0.1/a", "tracker:http://0.0.0.0/a", "tracker:http://[::1]/a",
            "tracker:http://[fd00::1]/a", "tracker:http://[::ffff:127.0.0.1]/a", "tracker:http://printer.local/a", "tracker:http://user:pw@t.example/a",
            "tracker:ftp://t.example/a", "tracker:file:///etc/passwd", "tracker:not a url", "tracker:", "udp://t.example:1/a", "dht:abc",
        ] {
            assert!(trackers_from_sources(&src(&[bad])).is_empty(), "{bad} must be refused");
        }
        let many: Vec<String> = (0..50).map(|i| format!("tracker:udp://t{i}.example:1/a")).collect();
        assert_eq!(trackers_from_sources(&many).len(), MAX_TRACKERS);
        assert!(trackers_from_sources(&[format!("tracker:udp://t.example/{}", "a".repeat(300))]).is_empty());
    }

    #[test]
    fn the_magnet_carries_encoded_trackers_and_nothing_an_addon_could_inject() {
        let h = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(magnet_uri_with_sources(h, &[]).unwrap(), magnet_uri(h).unwrap());
        let m = magnet_uri_with_sources(h, &["tracker:udp://t.example:1337/announce?a=1&b=2".into(), "tracker:udp://u.example/x#&dn=evil".into()]).unwrap();
        let parsed = librqbit::Magnet::parse(&m).unwrap();
        assert_eq!(parsed.as_id20().unwrap().as_string(), h);
        assert_eq!(parsed.trackers, ["udp://t.example:1337/announce?a=1&b=2", "udp://u.example/x#&dn=evil"], "round trip through the real magnet parser");
        assert!(parsed.name.is_none(), "an addon cannot smuggle `dn`/`so`/`xt` through a tracker value");
        assert!(matches!(magnet_uri_with_sources("zz", &[]), Err(TorrentError::InvalidInfoHash)));
    }

    #[test]
    fn clear_dir_empties_the_folder_but_keeps_it_and_never_follows_links() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("precious.txt"), "keep").unwrap();
        let dir = d.path().join("sources");
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/b/x.bin"), "x").unwrap();
        std::fs::write(dir.join("y.bin"), "y").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), dir.join("link")).unwrap();
        clear_dir(&dir).unwrap();
        assert!(dir.is_dir() && std::fs::read_dir(&dir).unwrap().next().is_none());
        assert!(outside.path().join("precious.txt").exists(), "a symlink is removed, its target is not touched");
        clear_dir(&d.path().join("missing")).unwrap(); // nothing to clear is fine
    }

    #[test]
    fn largest_file_prefers_the_first_on_a_tie() {
        assert_eq!(largest_file(&[]), None);
        assert_eq!(largest_file(&[5]), Some(0));
        assert_eq!(largest_file(&[1, 9, 3, 9]), Some(1));
    }
}
