//! Torrent streaming front-end (Stremio-style engine, Netflix-style interface):
//! AniList discovery → Nyaa sources → embedded librqbit engine → loopback HTTP URL played by
//! libmpv, with automatic Japanese subtitles. All network/torrent work runs on worker threads;
//! the UI only polls them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use eframe::egui::{
    self, Align, Align2, Button, Color32, ColorImage, ComboBox, CornerRadius, Frame,
    Margin, Pos2, Rect, RichText, ScrollArea, Stroke, TextureHandle,
    TextureOptions, Ui, Vec2,
};
use mirukana_stream::{
    Candidate, CatalogAnime, CategoryRow, SourceKind, StreamEngine, StreamInfo, StreamPrefs, StreamProgress,
    TorrentSubFile, category_page, fetch_anime_by_id, genre_rows, home_rows, rank_candidates, search_anime, search_sources,
};
use mirukana_sub_engine::online::{SubQuery, auto_find_japanese_sub};
use serde::{Deserialize, Serialize};

use crate::paths::{UserSettings, now_unix_secs};
use crate::theme::{
    ACCENT_GOLD, ACCENT_SAKURA, ACCENT_GREEN, ACCENT_PRIMARY, BG_DEEP, BG_ELEVATED, BG_PANEL, TEXT_MAIN,
    TEXT_MUTED,
};

/// "Continue watching" entry persisted in the user settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentEntry {
    pub anime: CatalogAnime,
    pub episode: u32,
    pub updated_at: u64,
}

/// Stable key used for resume positions (the loopback URL changes at every launch).
pub fn media_key(anime_id: u32, episode: u32) -> String {
    format!("anilist:{anime_id}:{episode}")
}

pub struct NowPlaying {
    pub anime: CatalogAnime,
    pub episode: u32,
    pub info: StreamInfo,
    pub source: Candidate,
    pub candidates: Vec<Candidate>,
}

struct ReadyStream {
    info: StreamInfo,
    source: Candidate,
    candidates: Vec<Candidate>,
}

struct PlayJob {
    anime: CatalogAnime,
    episode: u32,
    status: Arc<Mutex<String>>,
    rx: Receiver<Result<ReadyStream, String>>,
}

/// The "choose a source" sheet (Stremio-like list of releases).
struct Picker {
    anime: CatalogAnime,
    episode: u32,
    /// `None` while the search is running.
    candidates: Option<Vec<Candidate>>,
}

/// What the app must do after [`StreamState::poll`].
pub enum StreamEvent {
    /// The stream is ready: hand `url` to the player.
    Ready { url: String, key: String, title: String },
    Toast(String),
    /// A Japanese subtitle was found automatically (path, source name).
    Subtitle(PathBuf, String),
    /// A subtitle file in another language was fetched from the torrent.
    LangSubtitle(PathBuf),
}

mod browse;
#[allow(unused_imports)]
pub use browse::DiscoverOutput;

type EngineSlot = Arc<Mutex<Option<Arc<StreamEngine>>>>;
type HomeRows = Vec<CategoryRow>;

/// The "Voir tout" page of one category: a grid that grows 30 titles at a time.
pub struct CategoryView {
    pub key: &'static str,
    pub title: &'static str,
    pub items: Vec<CatalogAnime>,
    next_page: u32,
    has_next: bool,
    rx: Option<Receiver<Result<(Vec<CatalogAnime>, bool), String>>>,
}

/// Home rows arrive in two batches: the base rows first (`true` = replace), then the genre rows.
type RowsMsg = (bool, Result<HomeRows, String>);

pub struct StreamState {
    engine: EngineSlot,
    stream_cache_dir: PathBuf,
    sub_cache_dir: PathBuf,
    posters_dir: PathBuf,
    cache_dir: PathBuf,

    pub prefs: StreamPrefs,
    pub prefs_dirty: bool,
    pub show_settings: bool,

    // catalog
    pub query: String,
    search_active: bool,
    results: Vec<CatalogAnime>,
    rows: HomeRows,
    catalog_busy: bool,
    rows_rx: Option<Receiver<RowsMsg>>,
    category: Option<CategoryView>,
    search_rx: Option<Receiver<Result<Vec<CatalogAnime>, String>>>,
    detail_rx: Option<Receiver<Result<CatalogAnime, String>>>,
    pub detail: Option<CatalogAnime>,
    loaded_home: bool,

    // images: (anime id, is_banner)
    textures: HashMap<(u32, bool), TextureHandle>,
    img_pending: HashSet<(u32, bool)>,
    img_tx: Sender<(u32, bool)>,
    img_rx: Receiver<(u32, bool)>,

    // playback
    picker: Option<Picker>,
    sources_rx: Option<Receiver<Result<Vec<Candidate>, String>>>,
    job: Option<PlayJob>,
    pub now: Option<NowPlaying>,
    progress: Option<StreamProgress>,
    progress_age: f64,
    sub_rx: Option<Receiver<Result<(PathBuf, String), String>>>,
    lang_sub_rx: Option<Receiver<Result<PathBuf, String>>>,
    pub show_sources: bool,

    // Netflix-style browsing state
    hero_idx: usize,
    hero_t0: f64,
    row_cmd: Option<(String, f32)>,
}

impl StreamState {
    pub fn new(
        stream_cache_dir: PathBuf,
        sub_cache_dir: PathBuf,
        posters_dir: PathBuf,
        cache_dir: PathBuf,
        prefs: StreamPrefs,
    ) -> Self {
        let (img_tx, img_rx) = mpsc::channel();
        Self {
            engine: Arc::new(Mutex::new(None)),
            stream_cache_dir,
            sub_cache_dir,
            posters_dir,
            cache_dir,
            prefs,
            prefs_dirty: false,
            show_settings: false,
            query: String::new(),
            search_active: false,
            results: Vec::new(),
            rows: Vec::new(),
            catalog_busy: false,
            rows_rx: None,
            category: None,
            search_rx: None,
            detail_rx: None,
            detail: None,
            loaded_home: false,
            textures: HashMap::new(),
            img_pending: HashSet::new(),
            img_tx,
            img_rx,
            picker: None,
            sources_rx: None,
            job: None,
            now: None,
            progress: None,
            progress_age: 99.0,
            sub_rx: None,
            lang_sub_rx: None,
            show_sources: false,
            hero_idx: 0,
            hero_t0: 0.0,
            row_cmd: None,
        }
    }

    pub fn is_loading(&self) -> bool {
        self.job.is_some() || self.sources_rx.is_some()
    }

    pub fn loading_label(&self) -> Option<(String, String)> {
        if let Some(j) = &self.job {
            return Some((
                format!("{} — épisode {}", j.anime.display_title(), j.episode),
                j.status.lock().map(|s| s.clone()).unwrap_or_default(),
            ));
        }
        self.picker.as_ref().filter(|_| self.sources_rx.is_some()).map(|p| {
            (
                format!("{} — épisode {}", p.anime.display_title(), p.episode),
                "Recherche des sources torrent…".to_string(),
            )
        })
    }

    pub fn next_episode(&self) -> Option<(CatalogAnime, u32)> {
        let n = self.now.as_ref()?;
        (n.episode < n.anime.available_episodes()).then(|| (n.anime.clone(), n.episode + 1))
    }

    // ------------------------------------------------------------------ catalog

    fn load_home(&mut self, ctx: &egui::Context) {
        self.loaded_home = true;
        self.catalog_busy = true;
        let (tx, rx) = mpsc::channel();
        self.rows_rx = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let base = home_rows().map_err(|e| e.to_string());
            let ok = base.is_ok();
            let _ = tx.send((true, base));
            ctx.request_repaint();
            if ok {
                let _ = tx.send((false, genre_rows().map_err(|e| e.to_string())));
                ctx.request_repaint();
            }
        });
    }

    /// Opens the full grid of a category ("Voir tout") and fetches its first page.
    fn open_category(&mut self, ctx: &egui::Context, key: &'static str, title: &'static str) {
        self.category = Some(CategoryView { key, title, items: Vec::new(), next_page: 1, has_next: true, rx: None });
        self.more_category(ctx);
    }

    /// Fetches the next page of the open category, unless one is already on its way.
    fn more_category(&mut self, ctx: &egui::Context) {
        let Some(cv) = &mut self.category else { return };
        if cv.rx.is_some() || !cv.has_next {
            return;
        }
        let (tx, rx) = mpsc::channel();
        cv.rx = Some(rx);
        let (key, page) = (cv.key, cv.next_page);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(category_page(key, page).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    fn run_search(&mut self, ctx: &egui::Context) {
        let q = self.query.trim().to_string();
        if q.is_empty() {
            self.search_active = false;
            return;
        }
        self.search_active = true;
        self.category = None;
        self.catalog_busy = true;
        let (tx, rx) = mpsc::channel();
        self.search_rx = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(search_anime(&q).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    /// Opens the detail page right away and refreshes it (episode count) in the background.
    fn open_detail(&mut self, ctx: &egui::Context, a: CatalogAnime) {
        let id = a.id;
        self.detail = Some(a);
        let (tx, rx) = mpsc::channel();
        self.detail_rx = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(fetch_anime_by_id(id).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    fn img_path(&self, id: u32, banner: bool) -> PathBuf {
        self.posters_dir
            .join(format!("anilist_{id}{}.img", if banner { "_banner" } else { "" }))
    }

    /// Starts loading a cover / banner (disk cache first, then download).
    fn request_img(&mut self, ctx: &egui::Context, a: &CatalogAnime, banner: bool) {
        let key = (a.id, banner);
        let url = if banner { &a.banner_url } else { &a.cover_url };
        if self.textures.contains_key(&key) || self.img_pending.contains(&key) || url.is_empty() {
            return;
        }
        let path = self.img_path(a.id, banner);
        if path.exists() {
            if let Some(t) = load_texture(ctx, &path, &format!("anilist_{}_{banner}", a.id)) {
                self.textures.insert(key, t);
                return;
            }
        }
        self.img_pending.insert(key);
        let (url, tx, ctx) = (url.clone(), self.img_tx.clone(), ctx.clone());
        thread::spawn(move || {
            if let Ok(mut r) = ureq::get(&url).header("User-Agent", "Mirukana/3.0").call()
                && let Ok(bytes) = r.body_mut().with_config().limit(12 << 20).read_to_vec()
            {
                let _ = std::fs::write(&path, bytes);
            }
            let _ = tx.send(key);
            ctx.request_repaint();
        });
    }

    // ------------------------------------------------------------------ playing

    /// Step 1 of playback: look for torrents, then show the source list (or auto-start).
    pub fn play_episode(&mut self, ctx: &egui::Context, anime: CatalogAnime, episode: u32) {
        if self.job.is_some() {
            return;
        }
        self.picker = Some(Picker { anime: anime.clone(), episode, candidates: None });
        let (tx, rx) = mpsc::channel();
        self.sources_rx = Some(rx);
        let titles = search_titles(&anime);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(search_sources(&titles, episode).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    fn start_job(
        &mut self,
        ctx: &egui::Context,
        anime: CatalogAnime,
        episode: u32,
        preset: Option<Candidate>,
        known: Vec<Candidate>,
    ) {
        if self.job.is_some() {
            return;
        }
        if let Some(prev) = self.now.take() {
            self.stop_info(&prev.info);
        }
        self.progress = None;
        self.picker = None;
        let status = Arc::new(Mutex::new("Démarrage…".to_string()));
        let (tx, rx) = mpsc::channel();
        self.job = Some(PlayJob { anime: anime.clone(), episode, status: status.clone(), rx });

        let slot = self.engine.clone();
        let cache = self.stream_cache_dir.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let set = |s: &str| {
                if let Ok(mut g) = status.lock() {
                    *g = s.to_string();
                }
                ctx.request_repaint();
            };
            let res = (|| -> Result<ReadyStream, String> {
                let engine = {
                    let mut g = slot.lock().map_err(|e| e.to_string())?;
                    if g.is_none() {
                        set("Démarrage du moteur torrent…");
                        *g = Some(StreamEngine::new(cache).map_err(|e| format!("{e:#}"))?);
                    }
                    g.clone().unwrap()
                };

                let order: Vec<Candidate> = match preset {
                    Some(p) => vec![p],
                    None => known.iter().filter(|c| c.seeders > 0).take(4).cloned().collect(),
                };
                if order.is_empty() {
                    return Err(format!(
                        "Aucun torrent avec des seeders pour « {} », épisode {episode}.",
                        anime.display_title()
                    ));
                }

                let mut last_err = String::new();
                for c in order {
                    set(&format!("Connexion : {} ({} seeders)…", short(&c.title), c.seeders));
                    match engine.start(&c.magnet(), Some(episode), &|s| set(s)) {
                        Ok(info) => return Ok(ReadyStream { info, source: c, candidates: known }),
                        Err(e) => last_err = format!("{e:#}"),
                    }
                }
                Err(last_err)
            })();
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }

    fn stop_info(&self, info: &StreamInfo) {
        if let Ok(g) = self.engine.lock()
            && let Some(e) = g.as_ref()
        {
            e.stop(info);
        }
    }

    pub fn stop_all(&mut self) {
        if let Some(n) = self.now.take() {
            self.stop_info(&n.info);
        }
    }

    fn spawn_subtitle_search(&mut self, ctx: &egui::Context, jimaku_key: &str) {
        let Some(now) = &self.now else { return };
        let (tx, rx) = mpsc::channel();
        self.sub_rx = Some(rx);

        let engine = self.engine.lock().ok().and_then(|g| g.clone());
        let info = now.info.clone();
        let query = SubQuery {
            anilist_id: Some(now.anime.id),
            titles: sub_titles(&now.anime),
            episode: now.episode,
            release_hint: now.source.title.clone(),
        };
        let key = jimaku_key.to_string();
        let dest = self.sub_cache_dir.join(format!("{}_{}", now.anime.id, now.episode));
        let cache = self.cache_dir.clone();
        let ctx = ctx.clone();

        thread::spawn(move || {
            let res = (|| -> anyhow::Result<(PathBuf, String)> {
                // 1. A Japanese subtitle shipped inside the torrent.
                if let Some(engine) = &engine
                    && let Some(sub) = info.sub_files.iter().find(|s: &&TorrentSubFile| s.looks_japanese())
                    && let Ok(p) = engine.fetch_torrent_sub(&info, sub, &dest)
                {
                    return Ok((p, "le torrent".to_string()));
                }
                // 2. Jimaku (AniList id) → AJATT Kitsunekko mirror → kitsunekko.net
                let f = auto_find_japanese_sub(&query, &key, Some(&cache), &dest)?;
                Ok((f.path, f.source.to_string()))
            })();
            let _ = tx.send(res.map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    /// Is the automatic Japanese subtitle search still running?
    pub fn subtitle_search_running(&self) -> bool {
        self.sub_rx.is_some()
    }

    /// Names of the subtitle files shipped in the current torrent.
    pub fn torrent_sub_names(&self) -> Vec<(usize, String)> {
        self.now
            .as_ref()
            .map(|n| n.info.sub_files.iter().map(|s| (s.file_idx, s.name.clone())).collect())
            .unwrap_or_default()
    }

    /// Downloads one of the torrent's subtitle files (other languages than Japanese).
    pub fn fetch_torrent_sub_file(&mut self, ctx: &egui::Context, file_idx: usize) {
        let Some(now) = &self.now else { return };
        let Some(sub) = now.info.sub_files.iter().find(|s| s.file_idx == file_idx).cloned() else {
            return;
        };
        let Some(engine) = self.engine.lock().ok().and_then(|g| g.clone()) else { return };
        let info = now.info.clone();
        let dest = self.sub_cache_dir.join(format!("{}_{}_lang", now.anime.id, now.episode));
        let (tx, rx) = mpsc::channel();
        self.lang_sub_rx = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let res = engine.fetch_torrent_sub(&info, &sub, &dest).map_err(|e| e.to_string());
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }

    /// Re-run the automatic subtitle search (button in the player).
    pub fn retry_subtitles(&mut self, ctx: &egui::Context, jimaku_key: &str) {
        if self.sub_rx.is_none() {
            self.spawn_subtitle_search(ctx, jimaku_key);
        }
    }

    // ------------------------------------------------------------------ polling

    pub fn poll(&mut self, ctx: &egui::Context, dt: f64, jimaku_key: &str) -> Vec<StreamEvent> {
        let mut out = Vec::new();

        while let Some(rx) = &self.rows_rx {
            match rx.try_recv() {
                Ok((replace, res)) => {
                    match res {
                        Ok(rows) if replace => self.rows = rows,
                        Ok(rows) => self.rows.extend(rows),
                        Err(e) if replace => {
                            self.loaded_home = false; // allow a retry when the view is shown again
                            out.push(StreamEvent::Toast(format!("AniList indisponible : {e}")));
                        }
                        Err(_) => {} // the base rows are already on screen; the genre rows are a bonus
                    }
                    self.catalog_busy = self.search_rx.is_some();
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.rows_rx = None;
                    self.catalog_busy = self.search_rx.is_some();
                }
            }
        }
        if let Some(cv) = &mut self.category
            && let Some(rx) = &cv.rx
            && let Ok(res) = rx.try_recv()
        {
            cv.rx = None;
            match res {
                Ok((items, has_next)) => {
                    for a in items {
                        if !cv.items.iter().any(|b| b.id == a.id) {
                            cv.items.push(a);
                        }
                    }
                    cv.has_next = has_next;
                    cv.next_page += 1;
                }
                Err(e) => out.push(StreamEvent::Toast(format!("AniList indisponible : {e}"))),
            }
        }
        if let Some(rx) = &self.search_rx
            && let Ok(res) = rx.try_recv()
        {
            self.search_rx = None;
            self.catalog_busy = self.rows_rx.is_some();
            match res {
                Ok(items) => self.results = items,
                Err(e) => out.push(StreamEvent::Toast(format!("AniList indisponible : {e}"))),
            }
        }
        if let Some(rx) = &self.detail_rx
            && let Ok(res) = rx.try_recv()
        {
            self.detail_rx = None;
            if let Ok(fresh) = res
                && self.detail.as_ref().is_some_and(|d| d.id == fresh.id)
            {
                self.detail = Some(fresh);
            }
        }

        while let Ok(key) = self.img_rx.try_recv() {
            self.img_pending.remove(&key);
            if let Some(t) = load_texture(ctx, &self.img_path(key.0, key.1), &format!("anilist_{}_{}", key.0, key.1)) {
                self.textures.insert(key, t);
            }
        }

        // Sources found → show the list, or start the best one right away.
        if let Some(rx) = &self.sources_rx
            && let Ok(res) = rx.try_recv()
        {
            self.sources_rx = None;
            match res {
                Ok(mut list) => {
                    if let Some(p) = self.picker.take() {
                        rank_candidates(&mut list, p.episode, &self.prefs);
                        if self.prefs.auto_play {
                            self.start_job(ctx, p.anime, p.episode, None, list);
                        } else {
                            self.picker = Some(Picker { candidates: Some(list), ..p });
                        }
                    }
                }
                Err(e) => {
                    self.picker = None;
                    out.push(StreamEvent::Toast(format!("Recherche de sources impossible : {e}")));
                }
            }
        }

        if let Some(job) = &self.job
            && let Ok(res) = job.rx.try_recv()
        {
            let job = self.job.take().unwrap();
            match res {
                Ok(ready) => {
                    out.push(StreamEvent::Ready {
                        url: ready.info.url.clone(),
                        key: media_key(job.anime.id, job.episode),
                        title: format!("{} — Episode {}", job.anime.display_title(), job.episode),
                    });
                    self.now = Some(NowPlaying {
                        anime: job.anime,
                        episode: job.episode,
                        info: ready.info,
                        source: ready.source,
                        candidates: ready.candidates,
                    });
                    self.progress_age = 99.0;
                    self.spawn_subtitle_search(ctx, jimaku_key);
                }
                Err(e) => out.push(StreamEvent::Toast(format!("Lecture en streaming impossible : {e}"))),
            }
        }

        if let Some(rx) = &self.sub_rx
            && let Ok(res) = rx.try_recv()
        {
            self.sub_rx = None;
            match res {
                Ok((p, source)) => out.push(StreamEvent::Subtitle(p, source)),
                Err(e) => out.push(StreamEvent::Toast(format!(
                    "Aucun sous-titre japonais trouvé — {}",
                    truncate_chars(&e, 230)
                ))),
            }
        }

        if let Some(rx) = &self.lang_sub_rx
            && let Ok(res) = rx.try_recv()
        {
            self.lang_sub_rx = None;
            if let Ok(p) = res {
                out.push(StreamEvent::LangSubtitle(p));
            }
        }

        // Download stats (1 Hz).
        if let Some(now) = &self.now {
            self.progress_age += dt;
            if self.progress_age >= 1.0 {
                self.progress_age = 0.0;
                if let Ok(g) = self.engine.lock()
                    && let Some(e) = g.as_ref()
                {
                    self.progress = e.progress(&now.info);
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        out
    }

    pub fn push_recent(settings: &mut UserSettings, anime: &CatalogAnime, episode: u32) {
        settings.recent.retain(|r| r.anime.id != anime.id);
        settings.recent.insert(
            0,
            RecentEntry { anime: anime.clone(), episode, updated_at: now_unix_secs() },
        );
        settings.recent.truncate(15);
    }

    // ------------------------------------------------------------------ UI: HUD & loading

    /// Short status for the player stage ("⬇ 3.1 MiB/s · 24 peers · 12 % cached").
    pub fn hud_text(&self) -> Option<String> {
        let p = self.progress.as_ref()?;
        if let Some(e) = &p.error {
            return Some(format!("⚠ {e}"));
        }
        let pct = if p.file_len > 0 { p.file_downloaded as f64 / p.file_len as f64 * 100.0 } else { 0.0 };
        Some(format!("⬇ {:.1} Mio/s · {} pairs · {:.0} % en cache", p.down_mib_s, p.peers, pct))
    }

    /// Loading card shown while sources are searched / peers connect.
    pub fn render_loading_card(&self, ui: &mut Ui, center: Pos2) {
        let Some((title, status)) = self.loading_label() else { return };
        let rect = Rect::from_center_size(center, Vec2::new(480.0, 120.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            Frame::NONE
                .fill(BG_ELEVATED)
                .stroke(Stroke::new(1.0, ACCENT_PRIMARY.gamma_multiply(0.4)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(18))
                .show(ui, |ui| {
                    ui.set_width(444.0);
                    ui.label(RichText::new(title).size(17.0).strong().color(TEXT_MAIN));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(status).color(TEXT_MUTED));
                    });
                });
        });
    }

    // ------------------------------------------------------------------ UI: source list & settings

    /// Stremio-like list of releases (quality, source, size, seeders) for the chosen episode.
    pub fn render_picker_window(&mut self, ctx: &egui::Context) {
        if self.show_sources {
            self.show_sources = false;
            if let Some(n) = &self.now {
                self.picker = Some(Picker {
                    anime: n.anime.clone(),
                    episode: n.episode,
                    candidates: Some(n.candidates.clone()),
                });
            }
        }
        let Some(picker) = self.picker.take() else { return };

        let mut open = true;
        let mut chosen: Option<Candidate> = None;
        let mut prefs = self.prefs.clone();
        let mut candidates = picker.candidates.clone();
        let playing_label = self
            .now
            .as_ref()
            .filter(|n| n.anime.id == picker.anime.id && n.episode == picker.episode)
            .map(|n| short(&n.source.title));

        egui::Window::new(format!("{} — Épisode {}", picker.anime.display_title(), picker.episode))
            .open(&mut open)
            .collapsible(false)
            .default_width(640.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Qualité").on_hover_text("Résolution préférée : la meilleure source de cette qualité passe en premier.");
                    ComboBox::from_id_salt("pref_res")
                        .selected_text(res_label(prefs.resolution))
                        .width(90.0)
                        .show_ui(ui, |ui| {
                            for r in [0u32, 720, 1080, 2160] {
                                ui.selectable_value(&mut prefs.resolution, r, res_label(r));
                            }
                        });
                    ui.label("Origine").on_hover_text("Type de release préféré : Blu-ray, WEB ou TV.");
                    ComboBox::from_id_salt("pref_src")
                        .selected_text(prefs.source.label())
                        .width(110.0)
                        .show_ui(ui, |ui| {
                            for k in [SourceKind::Any, SourceKind::BluRay, SourceKind::Web, SourceKind::Tv] {
                                ui.selectable_value(&mut prefs.source, k, k.label());
                            }
                        });
                    ui.checkbox(&mut prefs.auto_play, "Toujours lancer la meilleure").on_hover_text("Saute cette liste et lance directement la source classée première.");
                });
                if let Some(label) = &playing_label {
                    ui.label(RichText::new(format!("En lecture : {label}")).size(12.0).color(ACCENT_GOLD));
                }
                ui.separator();

                match &candidates {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Recherche de torrents…").color(TEXT_MUTED));
                        });
                    }
                    Some(list) if list.is_empty() => {
                        ui.label(RichText::new("Aucun torrent trouvé pour cet épisode.").color(TEXT_MUTED));
                    }
                    Some(list) => {
                        ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                            for (i, c) in list.iter().take(40).enumerate() {
                                let best = i == 0 && c.seeders > 0;
                                Frame::NONE
                                    .fill(if best { ACCENT_PRIMARY.gamma_multiply(0.16) } else { BG_PANEL })
                                    .stroke(if best { Stroke::new(1.0, ACCENT_PRIMARY.gamma_multiply(0.6)) } else { Stroke::NONE })
                                    .corner_radius(CornerRadius::same(7))
                                    .inner_margin(Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.set_width(470.0);
                                                ui.horizontal_wrapped(|ui| {
                                                    if best {
                                                        ui.label(RichText::new("★ Meilleur choix").strong().color(ACCENT_GOLD));
                                                    }
                                                    for b in c.badges() {
                                                        ui.label(RichText::new(format!(" {b} ")).size(11.5).strong().background_color(BG_ELEVATED).color(TEXT_MAIN));
                                                    }
                                                });
                                                ui.label(RichText::new(short(&c.title)).size(12.0).color(TEXT_MUTED));
                                                ui.label(
                                                    RichText::new(format!("{} · 🌱 {} seeders", c.size_human(), c.seeders))
                                                        .size(11.5)
                                                        .color(if c.seeders >= 10 { ACCENT_GREEN } else if c.seeders > 0 { ACCENT_GOLD } else { Color32::from_rgb(220, 90, 90) }),
                                                );
                                            });
                                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                                if ui.add_enabled(c.seeders > 0, Button::new(RichText::new("▶ Lancer").strong())).clicked() {
                                                    chosen = Some(c.clone());
                                                }
                                            });
                                        });
                                    });
                                ui.add_space(3.0);
                            }
                        });
                    }
                }
            });

        if prefs.resolution != self.prefs.resolution
            || prefs.source != self.prefs.source
            || prefs.auto_play != self.prefs.auto_play
        {
            self.prefs = prefs;
            self.prefs_dirty = true;
            if let Some(list) = candidates.as_mut() {
                rank_candidates(list, picker.episode, &self.prefs);
            }
        }

        if let Some(c) = chosen {
            let list = candidates.unwrap_or_default();
            self.start_job(ctx, picker.anime, picker.episode, Some(c), list);
        } else if open {
            self.picker = Some(Picker { candidates, ..picker });
        } else {
            // window closed: abandon a running search too
            self.sources_rx = None;
        }
    }

    pub fn render_settings_window(&mut self, ctx: &egui::Context, jimaku_key: &mut String) -> bool {
        if !self.show_settings {
            return false;
        }
        let mut open = true;
        let mut key_changed = false;
        let mut prefs = self.prefs.clone();
        egui::Window::new("⚙ Réglages").open(&mut open).collapsible(false).show(ctx, |ui| {
            ui.label(RichText::new("Sous-titres japonais").strong());
            ui.label(
                RichText::new("Jimaku trouve le plus vite les sous-titres des nouvelles sorties. Crée un compte gratuit sur jimaku.cc et colle ta clé API ici (facultatif).")
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
            if ui
                .add(egui::TextEdit::singleline(jimaku_key).password(true).hint_text("Clé API Jimaku").desired_width(360.0))
                .changed()
            {
                key_changed = true;
            }
            ui.add_space(10.0);
            ui.label(RichText::new("Vidéo").strong());
            ui.horizontal(|ui| {
                ui.label("Qualité préférée");
                ComboBox::from_id_salt("set_res").selected_text(res_label(prefs.resolution)).show_ui(ui, |ui| {
                    for r in [0u32, 720, 1080, 2160] {
                        ui.selectable_value(&mut prefs.resolution, r, res_label(r));
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("Origine préférée");
                ComboBox::from_id_salt("set_src").selected_text(prefs.source.label()).show_ui(ui, |ui| {
                    for k in [SourceKind::Any, SourceKind::BluRay, SourceKind::Web, SourceKind::Tv] {
                        ui.selectable_value(&mut prefs.source, k, k.label());
                    }
                });
            });
            ui.checkbox(&mut prefs.auto_play, "Ne pas afficher la liste et lancer la meilleure source");
        });
        if prefs.resolution != self.prefs.resolution
            || prefs.source != self.prefs.source
            || prefs.auto_play != self.prefs.auto_play
        {
            self.prefs = prefs;
            self.prefs_dirty = true;
        }
        if !open {
            self.show_settings = false;
        }
        key_changed
    }
}

fn res_label(r: u32) -> &'static str {
    match r {
        0 => "Auto",
        720 => "720p",
        1080 => "1080p",
        _ => "4K",
    }
}

/// Titles used to find torrents (ASCII-friendly first).
fn search_titles(a: &CatalogAnime) -> Vec<String> {
    let mut v = Vec::new();
    for t in [&a.title_romaji, &a.title_english] {
        if !t.is_empty() && !v.contains(t) {
            v.push(t.clone());
        }
    }
    v.extend(a.synonyms.iter().filter(|s| s.is_ascii()).take(1).cloned());
    v
}

/// Titles used to match subtitle catalogs (romaji, English, Japanese, synonyms).
fn sub_titles(a: &CatalogAnime) -> Vec<String> {
    let mut v = Vec::new();
    for t in [&a.title_romaji, &a.title_english, &a.title_native] {
        if !t.is_empty() && !v.contains(t) {
            v.push(t.clone());
        }
    }
    v.extend(a.synonyms.iter().take(4).cloned());
    v
}

fn short(s: &str) -> String {
    truncate_chars(s, 90)
}

/// Cuts at a word boundary and appends an ellipsis.
fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    let cut = match cut.rfind(char::is_whitespace) {
        Some(i) if i > max / 2 => cut[..i].to_string(),
        _ => cut,
    };
    format!("{}…", cut.trim_end_matches([',', '.', ';', ':', ' ', '-']))
}

fn load_texture(ctx: &egui::Context, path: &Path, name: &str) -> Option<TextureHandle> {
    // The cache files are named `.img`: sniff the real format from the content, never the extension.
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture(name, color, TextureOptions::LINEAR))
}

/// Visual smoke tests: render the screens headlessly (wgpu + lavapipe) into PNG files.
/// `MIRUKANA_SHOT_DIR=/some/dir cargo test -p mirukana visual -- --ignored --nocapture`
#[cfg(test)]
mod visual {
    use super::*;
    use egui_kittest::Harness;

    struct Fixture {
        stream: StreamState,
        recent: Vec<RecentEntry>,
        play: Option<(CatalogAnime, u32)>,
        themed: bool,
        key: String,
    }

    fn pump(h: &mut Harness<'_, Fixture>, ms: u64, until: impl Fn(&Fixture) -> bool) {
        let t0 = std::time::Instant::now();
        while t0.elapsed().as_millis() < ms as u128 {
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(120));
            if until(h.state()) {
                h.step();
                h.step();
                break;
            }
        }
    }

    fn shot(h: &mut Harness<'_, Fixture>, name: &str) {
        let dir = std::env::var("MIRUKANA_SHOT_DIR").unwrap_or_else(|_| "/tmp".into());
        let img = h.render().expect("render");
        let path = format!("{dir}/{name}.png");
        img.save(&path).unwrap();
        println!("saved {path}");
    }

    #[test]
    #[ignore]
    fn screenshots() {
        let tmp = std::env::temp_dir().join("mirukana_visual");
        let _ = std::fs::remove_dir_all(&tmp);
        for d in ["stream", "subs", "posters", "cache"] {
            std::fs::create_dir_all(tmp.join(d)).unwrap();
        }
        let stream = StreamState::new(
            tmp.join("stream"),
            tmp.join("subs"),
            tmp.join("posters"),
            tmp.join("cache"),
            StreamPrefs::default(),
        );
        let fx = Fixture { stream, recent: Vec::new(), play: None, themed: false, key: String::new() };

        let mut h = Harness::builder()
            .with_size(Vec2::new(1280.0, 800.0))
            .wgpu()
            .build_ui_state(
                |ui, st: &mut Fixture| {
                    let ctx = ui.ctx().clone();
                    if !st.themed {
                        // fonts only become active on the next frame: skip drawing text now
                        crate::theme::apply_mirukana_theme(&ctx);
                        ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
                        st.themed = true;
                        return;
                    }
                    st.stream.poll(&ctx, 0.016, "");
                    let recent = st.recent.clone();
                    let o = st.stream.render_discover(ui, &recent, &|_| None, true);
                    if o.play.is_some() {
                        st.play = o.play;
                    }
                    st.stream.render_picker_window(&ctx);
                    let mut k = st.key.clone();
                    st.stream.render_settings_window(&ctx, &mut k);
                    st.key = k;
                },
                fx,
            );

        h.step();
        // 1. Home with real catalog data and images
        pump(&mut h, 40_000, |f| f.stream.textures.len() >= 40 && !f.stream.rows.is_empty());
        // pretend the user already watched something
        let first = h.state().stream.rows.first().and_then(|r| r.items.get(1)).cloned();
        if let Some(a) = first {
            h.state_mut().recent = vec![RecentEntry { anime: a, episode: 4, updated_at: 0 }];
        }
        pump(&mut h, 8_000, |_| false);
        shot(&mut h, "home");
        h.set_size(Vec2::new(1280.0, 1500.0));
        pump(&mut h, 4_000, |_| false);
        shot(&mut h, "home_tall");
        h.set_size(Vec2::new(1280.0, 800.0));

        // 2. Search results
        h.state_mut().stream.query = "Frieren".into();
        let ctx = h.ctx.clone();
        h.state_mut().stream.run_search(&ctx);
        pump(&mut h, 40_000, |f| !f.stream.results.is_empty() && f.stream.textures.len() >= 50);
        pump(&mut h, 6_000, |_| false);
        shot(&mut h, "search");

        // 4. Source picker
        let anime = h.state().stream.results.first().cloned().unwrap();
        let mk = |t: &str, seeders: u32, size: u64, raw: bool| Candidate {
            title: t.into(),
            info_hash: t.into(),
            seeders,
            size_bytes: size,
            is_raw: raw,
            is_batch: false,
        };
        let list = vec![
            mk("[SubsPlease] Sousou no Frieren - 05 (1080p) [A1B2C3D4].mkv", 412, 1_400_000_000, false),
            mk("[NanakoRaws] Sousou no Frieren - 05 (AT-X TV 1080p HEVC AAC)", 14, 900_000_000, true),
            mk("[Judas] Sousou no Frieren - 05 [BD 1080p HEVC 10bit Dual-Audio]", 38, 2_100_000_000, false),
            mk("[Erai-raws] Sousou no Frieren - 05 [720p][WEB][Multiple Subtitle]", 150, 650_000_000, false),
            mk("[Group] Sousou no Frieren - 05 [2160p UHD BDRemux]", 0, 9_800_000_000, false),
        ];
        h.state_mut().stream.picker = Some(Picker { anime, episode: 5, candidates: Some(list) });
        h.state_mut().stream.show_settings = true;
        pump(&mut h, 3_000, |_| false);
        shot(&mut h, "picker");
        h.state_mut().stream.picker = None;
        h.state_mut().stream.show_settings = false;

        // 3. Detail page
        let a = h.state().stream.results.first().cloned().unwrap();
        h.state_mut().stream.detail = Some(a);
        pump(&mut h, 6_000, |_| false);
        shot(&mut h, "detail");
    }
}
