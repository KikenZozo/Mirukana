//! Shared fixture: a `librqbit` seeder on loopback holding a two-file torrent, no DHT, no tracker, no Internet.
#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use immersion_torrent::{TorrentConfig, TorrentSession};
use librqbit::{create_torrent, AddTorrent, AddTorrentOptions, CreateTorrentOptions, Session, SessionOptions};

pub const MAIN_LEN: usize = 3 * 1024 * 1024 + 12345; // the "episode": the largest file
pub const SIDE_LEN: usize = 1024 * 1024; // a second file the player must NOT download

pub fn bytes(seed: u32, len: usize) -> Vec<u8> {
    let mut x = seed;
    (0..len).map(|_| { x = x.wrapping_mul(1664525).wrapping_add(1013904223); (x >> 24) as u8 }).collect()
}

pub struct Fixture {
    pub _dirs: (tempfile::TempDir, tempfile::TempDir),
    pub hash: String,
    pub seeder: std::sync::Arc<Session>,
    pub seed_addr: std::net::SocketAddr,
    pub leech_dir: std::path::PathBuf,
    pub main: Vec<u8>,
}

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

pub async fn fixture() -> Fixture {
    fixture_with_main(bytes(7, MAIN_LEN)).await
}

/// Same torrent with other bytes for `b_main.bin` (e.g. a real video file).
pub async fn fixture_with_main(main: Vec<u8>) -> Fixture {
    let seed_root = tempfile::tempdir().unwrap();
    let leech_root = tempfile::tempdir().unwrap();
    let pack = seed_root.path().join("pack");
    std::fs::create_dir_all(&pack).unwrap();
    // file order in a torrent is by path: `a_side.bin` is index 0, `b_main.bin` index 1 (so "index 0" is NOT the answer)
    std::fs::write(pack.join("a_side.bin"), bytes(3, SIDE_LEN)).unwrap();
    std::fs::write(pack.join("b_main.bin"), &main).unwrap();

    let created = create_torrent(Path::new(&pack), CreateTorrentOptions { name: None, piece_length: Some(256 * 1024) }).await.unwrap();
    let hash = created.info_hash().as_string();

    let port = free_port();
    let seeder = Session::new_with_opts(
        seed_root.path().to_path_buf(),
        SessionOptions { disable_dht: true, disable_dht_persistence: true, listen_port_range: Some(port..port + 1), ..Default::default() },
    )
    .await
    .unwrap();
    let h = seeder
        .add_torrent(AddTorrent::from_bytes(created.as_bytes().unwrap()), Some(AddTorrentOptions { overwrite: true, ..Default::default() }))
        .await
        .unwrap()
        .into_handle()
        .unwrap();
    h.wait_until_initialized().await.unwrap();
    for _ in 0..100 {
        if h.stats().finished { break; }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(h.stats().finished, "the seeder must already own every piece");
    Fixture { _dirs: (seed_root, leech_root), hash, seeder, seed_addr: ([127, 0, 0, 1], port).into(), leech_dir: std::path::PathBuf::new(), main }
}

pub async fn leecher(f: &mut Fixture) -> TorrentSession {
    f.leech_dir = f._dirs.1.path().to_path_buf();
    TorrentSession::with_config(
        f.leech_dir.clone(),
        TorrentConfig { disable_dht: true, listen_port_range: None, initial_peers: vec![f.seed_addr] },
    )
    .await
    .unwrap()
}

pub fn client_http() -> reqwest::Client {
    // never go through the sandbox / system proxy for loopback
    reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(60)).build().unwrap()
}

