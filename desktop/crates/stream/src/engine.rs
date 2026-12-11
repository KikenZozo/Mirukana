use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use librqbit::api::TorrentIdOrHash;
use librqbit::http_api::{HttpApi, HttpApiOptions};
use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, Api, Session, SessionOptions};
use tokio::runtime::Runtime;

const VIDEO_EXTS: [&str; 7] = ["mkv", "mp4", "webm", "avi", "mov", "ts", "m2ts"];
const SUB_EXTS: [&str; 4] = ["srt", "ass", "ssa", "vtt"];

fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// A subtitle file shipped inside the torrent (next to the video).
#[derive(Debug, Clone)]
pub struct TorrentSubFile {
    pub file_idx: usize,
    pub name: String,
}

impl TorrentSubFile {
    pub fn looks_japanese(&self) -> bool {
        let n = self.name.to_lowercase();
        n.contains(".ja.")
            || n.contains(".jp.")
            || n.contains(".jpn.")
            || n.contains("japanese")
            || n.contains("[jp")
            || n.contains("_jp")
            || n.contains("日本語")
            || n.contains("jpsc")
            || n.contains("jptc")
    }
}

/// Everything the player needs to start streaming.
#[derive(Debug, Clone)]
pub struct StreamInfo {
    pub torrent_id: usize,
    pub file_idx: usize,
    pub file_name: String,
    pub file_len: u64,
    /// `http://127.0.0.1:<port>/torrents/<id>/stream/<file>` (supports HTTP Range → seeking).
    pub url: String,
    pub sub_files: Vec<TorrentSubFile>,
}

#[derive(Debug, Clone, Default)]
pub struct StreamProgress {
    pub state: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub file_downloaded: u64,
    pub file_len: u64,
    pub down_mib_s: f64,
    pub peers: usize,
    pub error: Option<String>,
}

/// Embedded BitTorrent client + loopback HTTP streaming server.
pub struct StreamEngine {
    rt: Runtime,
    session: Arc<Session>,
    port: u16,
}

impl StreamEngine {
    /// `cache_dir` is wiped at start-up: streamed data is temporary by design.
    pub fn new(cache_dir: PathBuf) -> Result<Arc<Self>> {
        let _ = std::fs::remove_dir_all(&cache_dir);
        std::fs::create_dir_all(&cache_dir)?;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .thread_name("mirukana-torrent")
            .build()?;

        let (session, port) = rt.block_on(async {
            let session = Session::new_with_opts(
                cache_dir,
                SessionOptions {
                    persistence: None,
                    fastresume: false,
                    ..Default::default()
                },
            )
            .await
            .context("Unable to start the torrent engine")?;

            let listener = librqbit_dualstack_sockets::TcpListener::bind_tcp(
                "127.0.0.1:0".parse()?,
                Default::default(),
            )?;
            let port = listener.bind_addr().port();
            let api = Api::new(session.clone(), None, None);
            let http = HttpApi::new(
                api,
                Some(HttpApiOptions {
                    read_only: true,
                    ..Default::default()
                }),
            );
            tokio::spawn(async move {
                if let Err(e) = http.make_http_api_and_run(listener, None).await {
                    log::error!("stream http server stopped: {e:#}");
                }
            });
            Ok::<_, anyhow::Error>((session, port))
        })?;

        Ok(Arc::new(Self { rt, session, port }))
    }

    /// Resolves the magnet, picks the right video file (the wanted episode in a batch,
    /// otherwise the biggest video), selects only what is needed and returns the stream URL.
    /// Blocking: call it from a worker thread.
    pub fn start(
        &self,
        magnet: &str,
        episode: Option<u32>,
        on_status: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<StreamInfo> {
        let session = self.session.clone();
        let port = self.port;
        let magnet = magnet.to_string();
        let magnet_fallback = magnet.clone();
        self.rt.block_on(async move {
            on_status("Fetching torrent metadata…");
            let listed = tokio::time::timeout(
                Duration::from_secs(75),
                session.add_torrent(
                    AddTorrent::from_url(magnet),
                    Some(AddTorrentOptions {
                        list_only: true,
                        ..Default::default()
                    }),
                ),
            )
            .await
            .map_err(|_| anyhow!("No peers answered (torrent has no seeders right now)"))??;

            let AddTorrentResponse::ListOnly(info) = listed else {
                bail!("Unexpected torrent response");
            };

            let files: Vec<(usize, String, u64)> = info
                .info
                .iter_file_details()
                .enumerate()
                .map(|(i, f)| {
                    let name = f.filename.to_pathbuf().to_string_lossy().replace('\\', "/");
                    (i, name, f.len)
                })
                .collect();

            let videos: Vec<&(usize, String, u64)> = files
                .iter()
                .filter(|(_, n, _)| VIDEO_EXTS.contains(&ext_of(n).as_str()))
                .collect();
            if videos.is_empty() {
                bail!("This torrent contains no video file");
            }

            let chosen = pick_video(&videos, episode);
            let (file_idx, file_name, file_len) = chosen.clone();

            let stem_dir = file_name.rsplit_once('/').map(|(d, _)| d.to_string());
            let mut sub_files: Vec<TorrentSubFile> = files
                .iter()
                .filter(|(_, n, _)| SUB_EXTS.contains(&ext_of(n).as_str()))
                .filter(|(_, n, _)| {
                    videos.len() == 1
                        || episode.is_none_or(|e| name_has_episode(n, e))
                        || n.rsplit_once('/').map(|(d, _)| d.to_string()) == stem_dir
                            && videos.len() == 1
                })
                .take(12)
                .map(|(i, n, _)| TorrentSubFile {
                    file_idx: *i,
                    name: n.rsplit('/').next().unwrap_or(n).to_string(),
                })
                .collect();
            sub_files.sort_by_key(|s| !s.looks_japanese());

            let mut only: Vec<usize> = vec![file_idx];
            only.extend(sub_files.iter().map(|s| s.file_idx));

            on_status("Connecting to peers…");
            let opts = || AddTorrentOptions {
                only_files: Some(only.clone()),
                overwrite: true,
                ..Default::default()
            };
            let resp = match session
                .add_torrent(AddTorrent::from_bytes(info.torrent_bytes.clone()), Some(opts()))
                .await
            {
                Ok(r) => r,
                // Fall back to the magnet (metadata is re-resolved) if the cached .torrent is rejected.
                Err(_) => session.add_torrent(AddTorrent::from_url(magnet_fallback), Some(opts())).await?,
            };
            let (torrent_id, handle) = match resp {
                AddTorrentResponse::Added(id, h) | AddTorrentResponse::AlreadyManaged(id, h) => (id, h),
                AddTorrentResponse::ListOnly(_) => bail!("Unexpected list-only response"),
            };
            handle.wait_until_initialized().await?;

            Ok(StreamInfo {
                torrent_id,
                file_idx,
                file_name: file_name.rsplit('/').next().unwrap_or(&file_name).to_string(),
                file_len,
                url: format!("http://127.0.0.1:{port}/torrents/{torrent_id}/stream/{file_idx}"),
                sub_files,
            })
        })
    }

    pub fn progress(&self, info: &StreamInfo) -> Option<StreamProgress> {
        let handle = self
            .session
            .get(TorrentIdOrHash::Id(info.torrent_id))?;
        let st = handle.stats();
        let (down, peers) = st
            .live
            .as_ref()
            .map(|l| (l.download_speed.mbps, l.snapshot.peer_stats.live as usize))
            .unwrap_or((0.0, 0));
        Some(StreamProgress {
            state: st.state.to_string(),
            downloaded_bytes: st.progress_bytes,
            total_bytes: st.total_bytes,
            file_downloaded: st.file_progress.get(info.file_idx).copied().unwrap_or(0),
            file_len: info.file_len,
            down_mib_s: down,
            peers,
            error: st.error.clone(),
        })
    }

    /// Downloads a subtitle shipped in the torrent through the local stream server.
    pub fn fetch_torrent_sub(
        &self,
        info: &StreamInfo,
        sub: &TorrentSubFile,
        dest_dir: &Path,
    ) -> Result<PathBuf> {
        std::fs::create_dir_all(dest_dir)?;
        let url = format!(
            "http://127.0.0.1:{}/torrents/{}/stream/{}",
            self.port, info.torrent_id, sub.file_idx
        );
        let mut resp = ureq::get(&url)
            .config()
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .call()
            .context("Subtitle download from torrent failed")?;
        let bytes = resp.body_mut().with_config().limit(20 * 1024 * 1024).read_to_vec()?;
        let safe: String = sub
            .name
            .chars()
            .map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') { c } else { '_' })
            .collect();
        let out = dest_dir.join(safe);
        std::fs::write(&out, bytes)?;
        Ok(out)
    }

    /// Stops the torrent and deletes its data (streaming leaves nothing behind).
    pub fn stop(&self, info: &StreamInfo) {
        let session = self.session.clone();
        let id = info.torrent_id;
        self.rt.spawn(async move {
            let _ = session.delete(TorrentIdOrHash::Id(id), true).await;
        });
    }
}

fn name_has_episode(name: &str, ep: u32) -> bool {
    let n = format!(" {} ", name.to_lowercase().replace(['_', '.', '[', ']', '(', ')'], " "));
    [
        format!(" {ep:02} "),
        format!(" {ep:03} "),
        format!(" e{ep:02} "),
        format!(" ep{ep:02} "),
        format!(" {ep:02}v2 "),
        format!(" {ep:02}v3 "),
    ]
    .iter()
    .any(|p| n.contains(p.as_str()))
}

fn pick_video<'a>(
    videos: &[&'a (usize, String, u64)],
    episode: Option<u32>,
) -> &'a (usize, String, u64) {
    if let Some(ep) = episode {
        let mut hits: Vec<&&(usize, String, u64)> = videos
            .iter()
            .filter(|(_, n, _)| name_has_episode(n.rsplit('/').next().unwrap_or(n), ep))
            .collect();
        hits.sort_by_key(|(_, _, len)| std::cmp::Reverse(*len));
        if let Some(h) = hits.first() {
            return h;
        }
        if videos.len() > 1 {
            // Batch whose naming we cannot parse: fall back to file order.
            let mut sorted: Vec<&&(usize, String, u64)> = videos.iter().collect();
            sorted.sort_by(|a, b| a.1.cmp(&b.1));
            if let Some(h) = sorted.get(ep.saturating_sub(1) as usize) {
                return h;
            }
        }
    }
    videos.iter().max_by_key(|(_, _, l)| *l).unwrap()
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_episode_in_batch() {
        let v = [
            (0usize, "S/[G] Show - 01.mkv".to_string(), 30u64),
            (1, "S/[G] Show - 02.mkv".to_string(), 10),
            (2, "S/[G] Show - 03.mkv".to_string(), 10),
        ];
        let refs: Vec<&(usize, String, u64)> = v.iter().collect();
        assert_eq!(pick_video(&refs, Some(2)).0, 1);
        assert_eq!(pick_video(&refs, None).0, 0);
    }
}
