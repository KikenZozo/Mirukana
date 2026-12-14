use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use eframe::egui::{
    self, Align, Align2, Area, Button, CentralPanel, Color32, ComboBox, CornerRadius, FontId,
    Frame, Galley, Id, Key, Margin, Order, Painter, Panel, Pos2, ProgressBar, Rect, RichText,
    ScrollArea, Sense, Stroke, Ui, Vec2, ViewportCommand, Window,
};
use mirukana_jp_core::{
    AnkiClient, AnkiConfig, DictEntry, DictLanguage, EpisodeCoverage, JpDatabase, JpToken,
    JpTokenizer, KanjiInfo, MinedCard, PartOfSpeech, SentenceScore, WordStatus, contains_japanese,
    katakana_to_hiragana,
};
use mirukana_mpv::{GlProcFn, MediaTrackInfo, MpvGlPlayer, SubDrawMode, extract_audio_wav_standalone};
use mirukana_sub_engine::online::{
    AnimeSubDir, RemoteSubFile, download_and_extract_subs, fetch_kitsunekko_files,
    fetch_kitsunekko_index, search_jimaku,
};
use mirukana_sub_engine::sync::{
    OffsetEstimate, align_subtitle_track_to_spans, estimate_offset_in_window_confirmed,
    estimate_offset_vs_reference,
    extract_speech_spans_from_wav_16le, save_track_as_srt,
};
use mirukana_sub_engine::{SubtitleTrack, format_time, strip_subtitle_tags};

use crate::demo::build_demo_track;
use crate::official::{self, Official};
use mirukana_sub_probe::SubLook;
use crate::streaming::{StreamEvent, StreamState};
use crate::sublang::SubLang;
use mirukana_stream::CatalogAnime;
use crate::paths::{AppPaths, UserSettings, WatchEntry, now_unix_secs};
use crate::theme::{
    ACCENT_GOLD, ACCENT_GREEN, ACCENT_PRIMARY, ACCENT_SAKURA, BG_DEEP, BG_ELEVATED, BG_PANEL,
    TEXT_MAIN, TEXT_MUTED, apply_mirukana_theme,
};
use crate::whisper::{TranscribeEvent, run_standalone_whisper};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppView {
    Player,
    Discover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PopupTab {
    Dictionary,
    Kanji,
}

/// Where the classic (non-Japanese) subtitle line comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ClassicSource {
    #[default]
    None,
    /// A text track of the video container, read through mpv's secondary subtitle slot.
    Embedded,
    /// A subtitle file of the torrent is being downloaded.
    Fetching,
    /// A subtitle file shipped in the torrent.
    Sidecar,
    /// Machine translation of the Japanese line.
    Machine,
}

/// Aligns external Japanese subtitles on a text track of the video itself (already in sync with
/// the picture), collected while playing: no audio decoding.
#[derive(Default)]
struct RefSync {
    key: Option<String>,
    track_id: Option<i64>,
    cues: Vec<(f64, f64)>,
    /// 0.2 s bins that were actually watched (seeks leave unobserved gaps).
    observed: Vec<bool>,
    watched: usize,
    last_now: f64,
    next_check_at: usize,
    attempts: u32,
    done: bool,
    gave_up: bool,
}

#[derive(Default)]
struct ClassicSub {
    source: ClassicSource,
    resolved_for: Option<(String, SubLang)>,
    track: Option<SubtitleTrack>,
    embedded_text: String,
}

/// The translation line under the Japanese subtitle: the release's own track in the chosen language when it has
/// one (read through mpv's secondary subtitle slot), machine translation otherwise.
#[derive(Default)]
struct TransTrack {
    resolved_for: Option<(String, &'static str)>,
    embedded: Option<i64>,
}

/// State of a sentence translation (hidden strip that is revealed on hover).
#[derive(Clone)]
enum TransState {
    Pending,
    Ready(String),
    Failed(String),
}

#[derive(Clone)]
struct CachedLine {
    tokens: Vec<JpToken>,
    score: SentenceScore,
}

#[derive(Clone)]
struct SelectedWordPopup {
    token: JpToken,
    target_lemma: String,
    target_reading: String,
    entries: Vec<DictEntry>,
    kanji_list: Vec<KanjiInfo>,
    pitch_accents: Vec<u8>,
    sentence_jp: String,
    anchor_pos: Pos2,
    pinned: bool,
    tab: PopupTab,
}

enum OnlineSubEvent {
    Catalog(Result<Vec<AnimeSubDir>, String>),
    Files {
        title: String,
        res: Result<Vec<RemoteSubFile>, String>,
    },
    Downloaded(Result<Vec<PathBuf>, String>),
}

pub struct MirukanaApp {
    paths: AppPaths,
    settings: UserSettings,
    view: AppView,

    // Moteur NLP & Dictionnaire JitenReader (JMdict FR/EN + Kanjidic2 + Pitch Accent)
    tokenizer: Option<JpTokenizer>,
    db: JpDatabase,
    dict_import_rx: Option<Receiver<Result<(usize, usize), String>>>,
    line_cache: HashMap<String, CachedLine>,
    translations: HashMap<String, TransState>,
    classic: ClassicSub,
    /// Where the translation line shown under the Japanese subtitle comes from.
    trans_track: TransTrack,
    refsync: RefSync,
    last_secondary: (String, Option<f64>, Option<f64>),
    sub_source: String,
    official: Official,
    /// The current line could not be measured: the application draws it itself (still clickable) and mpv's copy is hidden.
    official_fallback: bool,
    /// Automatic alignment only runs when the viewer asks for it (More ▸ Auto-align), never by itself.
    sync_requested: bool,
    /// A local video to open as soon as the player exists: (video, optional subtitle file). From the command line or a drop.
    pending_open: Option<(PathBuf, Option<PathBuf>)>,
    sync_status: String,
    sync_original_offset: Option<f64>,
    sync_confirm: Option<f64>,
    preroll: Option<std::time::Instant>,
    quick_sync_rx: Option<Receiver<Result<OffsetEstimate, String>>>,
    quick_sync_done_for: Option<String>,
    quick_sync_next_try: f64,
    quick_sync_tries: u32,
    trans_tx: mpsc::Sender<(String, Result<String, String>)>,
    trans_rx: Receiver<(String, Result<String, String>)>,
    trans_inflight: usize,

    // Vidéo & libmpv
    proc_fn: Option<GlProcFn>,
    mpv_init_attempted: bool,
    mpv: Option<MpvGlPlayer>,
    current_video_path: Option<PathBuf>,
    current_sub_path: Option<PathBuf>,
    pending_resume_seek_sec: Option<f64>,
    last_watch_save_elapsed: f64,
    tracks: Vec<MediaTrackInfo>,
    auto_selected_sub_for_current_video: bool,
    mkv_has_no_jp_subs: bool,
    selected_audio_id: Option<i64>,
    selected_emb_jp_id: Option<i64>,

    // Plein écran pur + mini-dock sur les 6px tout en bas
    was_fullscreen: bool,
    pre_fullscreen_transcript: bool,
    zoom_fill: bool,
    last_pointer_pos: Option<Pos2>,
    mouse_idle_sec: f64,
    fs_hover_dock: bool,

    // Horloge simulée du mode Démo
    demo_playing: bool,
    demo_time_sec: f64,
    demo_duration_sec: f64,

    // Sous-titres 100 % Japonais
    jp_track: SubtitleTrack,
    live_embedded_primary: String,
    last_auto_paused_cue: Option<usize>,
    auto_paused_by_hover: bool,

    // Whisper autonome & Alass recalage auto
    transcribe_rx: Option<Receiver<TranscribeEvent>>,
    transcribe_status: Option<(String, u8)>,
    alass_rx: Option<Receiver<Result<(SubtitleTrack, f64, Option<PathBuf>), String>>>,

    // Panneau Transcription & Couverture
    show_transcript: bool,
    transcript_search: String,
    filter_i_plus_one_only: bool,

    // Streaming torrent (catalogue AniList + Nyaa + librqbit)
    stream: StreamState,
    pending_play: Option<(CatalogAnime, u32)>,
    pending_auto_sub: Option<(PathBuf, String)>,
    current_media_key: Option<String>,
    current_title: String,

    // Catalogue sous-titres en ligne (Kitsunekko / Jimaku)
    show_online_subs_modal: bool,
    online_query: String,
    online_catalog: Vec<AnimeSubDir>,
    online_files: Vec<RemoteSubFile>,
    online_selected_dir_title: String,
    online_busy: Option<String>,
    online_rx: Option<Receiver<OnlineSubEvent>>,

    // Popup JitenReader, Pistes & Anki
    active_word: Option<SelectedWordPopup>,
    show_tracks_modal: bool,
    show_anki_modal: bool,
    anki_cfg: AnkiConfig,
    anki_decks: Vec<String>,
    anki_models: Vec<String>,
    anki_fields: Vec<String>,
    anki_sync_rx: Option<Receiver<Result<(usize, usize), String>>>,
    toast_msg: Option<(String, f64)>,

    // Téléchargement asynchrone de libmpv-2.dll
    dll_install_rx: Option<Receiver<Result<String, String>>>,
}

impl MirukanaApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_mirukana_theme(&cc.egui_ctx);

        let paths = AppPaths::init().expect("Failed to initialize Mirukana AppData directory");
        let settings = paths.load_settings();

        let tokenizer = match JpTokenizer::new() {
            Ok(t) => Some(t),
            Err(e) => {
                log::error!("Tokenizer init error: {e}");
                None
            }
        };

        let db = JpDatabase::open(paths.db_path())
            .unwrap_or_else(|_| JpDatabase::open_in_memory().expect("SQLite in-memory fallback"));

        if db.known_word_count() == 0 {
            for w in [
                "今日", "新しい", "始まる", "私", "俺", "君", "世界", "昨日", "大丈夫", "声",
            ] {
                let _ = db.set_word_status(w, WordStatus::Known);
            }
        }

        let anki_cfg: AnkiConfig = std::fs::read_to_string(paths.anki_cfg_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        let paths_stream_cache = paths.stream_cache_dir();
        let paths_sub_cache = paths.sub_cache_dir();
        let paths_posters = paths.posters_dir();
        let paths_cache = paths.cache_dir();
        let stream_prefs = settings.stream_prefs.clone();

        let (trans_tx, trans_rx) = mpsc::channel();
        let mut app = Self {
            paths,
            settings,
            view: AppView::Discover,
            tokenizer,
            db,
            dict_import_rx: None,
            line_cache: HashMap::new(),
            translations: HashMap::new(),
            classic: ClassicSub::default(),
            trans_track: TransTrack::default(),
            refsync: RefSync::default(),
            last_secondary: (String::new(), None, None),
            sub_source: String::new(),
            official: Official::default(),
            official_fallback: false,
            sync_requested: false,
            pending_open: parse_open_args(),
            sync_status: String::new(),
            sync_original_offset: None,
            sync_confirm: None,
            preroll: None,
            quick_sync_rx: None,
            quick_sync_done_for: None,
            quick_sync_next_try: 0.0,
            quick_sync_tries: 0,
            trans_tx,
            trans_rx,
            trans_inflight: 0,
            proc_fn: cc.get_proc_address.clone(),
            mpv_init_attempted: false,
            mpv: None,
            current_video_path: None,
            current_sub_path: None,
            pending_resume_seek_sec: None,
            last_watch_save_elapsed: 0.0,
            tracks: Vec::new(),
            auto_selected_sub_for_current_video: false,
            mkv_has_no_jp_subs: false,
            selected_audio_id: None,
            selected_emb_jp_id: None,
            was_fullscreen: false,
            pre_fullscreen_transcript: true,
            zoom_fill: false,
            last_pointer_pos: None,
            mouse_idle_sec: 0.0,
            fs_hover_dock: false,
            demo_playing: false,
            demo_time_sec: 1.0,
            demo_duration_sec: 30.5,
            jp_track: build_demo_track(),
            live_embedded_primary: String::new(),
            last_auto_paused_cue: None,
            auto_paused_by_hover: false,
            transcribe_rx: None,
            transcribe_status: None,
            alass_rx: None,
            show_transcript: true,
            transcript_search: String::new(),
            filter_i_plus_one_only: false,
            stream: StreamState::new(
                paths_stream_cache,
                paths_sub_cache,
                paths_posters,
                paths_cache,
                stream_prefs,
            ),
            pending_play: None,
            pending_auto_sub: None,
            current_media_key: None,
            current_title: String::new(),
            show_online_subs_modal: false,
            online_query: String::new(),
            online_catalog: Vec::new(),
            online_files: Vec::new(),
            online_selected_dir_title: String::new(),
            online_busy: None,
            online_rx: None,
            active_word: None,
            show_tracks_modal: false,
            show_anki_modal: false,
            anki_cfg,
            anki_decks: Vec::new(),
            anki_models: Vec::new(),
            anki_fields: Vec::new(),
            anki_sync_rx: None,
            toast_msg: None,
            dll_install_rx: None,
        };

        if app.db.dict_entry_count() < 1000 && Path::new("data/dict/jmdict-eng.json").exists() {
            app.spawn_jmdict_import();
        }

        app
    }

    fn save_settings(&self) {
        self.paths.save_settings(&self.settings);
    }

    fn save_anki_config(&self) {
        if let Ok(json) = serde_json::to_string_pretty(&self.anki_cfg) {
            let _ = std::fs::write(self.paths.anki_cfg_path(), json);
        }
    }

    fn spawn_jmdict_import(&mut self) {
        if self.dict_import_rx.is_some() {
            return;
        }
        let db_path = self.paths.db_path();
        let (tx, rx) = mpsc::channel();
        self.dict_import_rx = Some(rx);
        self.show_toast("Indexation du dictionnaire (JMdict, KANJIDIC2, accents)…");

        thread::spawn(move || {
            let res = (|| -> anyhow::Result<(usize, usize)> {
                let mut bg_db = JpDatabase::open(&db_path)?;
                let (w, k) = bg_db.import_jmdict_multilang(Path::new("data/dict"))?;
                let _ = bg_db.import_pitch_accents_tsv(Path::new("data/dict/accents.txt"));
                Ok((w, k))
            })();
            let _ = tx.send(res.map_err(|e| e.to_string()));
        });
    }

    fn try_init_mpv(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.mpv_init_attempted = true;
        let Some(gl) = frame.gl().cloned() else {
            return;
        };

        let proc_fn = self.proc_fn.clone();
        if let Ok(player) = MpvGlPlayer::new(&gl, ctx.clone(), proc_fn, |native_tex| {
            frame.register_native_glow_texture(native_tex)
        }) {
            log::info!("libmpv initialisé depuis {:?}", player.loaded_dll_path);
            player.set_volume(self.settings.volume);
            player.set_speed(self.settings.speed);
            self.mpv = Some(player);
        }
    }

    fn is_fullscreen(&self, ctx: &egui::Context) -> bool {
        ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, enable: bool) {
        if enable {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
            ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
            ctx.send_viewport_cmd(ViewportCommand::Decorations(true));
        }
        self.mouse_idle_sec = 0.0;
        self.fs_hover_dock = false;
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        let next = !self.is_fullscreen(ctx);
        self.set_fullscreen(ctx, next);
    }

    fn current_time(&self) -> f64 {
        if self.current_video_path.is_some()
            && let Some(mpv) = &self.mpv
        {
            mpv.time_pos()
        } else {
            self.demo_time_sec
        }
    }

    fn total_duration(&self) -> f64 {
        if self.current_video_path.is_some()
            && let Some(mpv) = &self.mpv
        {
            mpv.duration().max(0.1)
        } else {
            self.demo_duration_sec
        }
    }

    fn is_paused(&self) -> bool {
        if self.current_video_path.is_some()
            && let Some(mpv) = &self.mpv
        {
            mpv.is_paused()
        } else {
            !self.demo_playing
        }
    }

    fn set_paused(&mut self, paused: bool) {
        if self.current_video_path.is_some()
            && let Some(mpv) = &self.mpv
        {
            mpv.set_paused(paused);
        } else {
            self.demo_playing = !paused;
        }
    }

    fn toggle_pause(&mut self) {
        if self.preroll.is_some() {
            self.finish_preroll();
            return;
        }
        self.set_paused(!self.is_paused());
    }

    fn seek_to(&mut self, sec: f64) {
        let clamped = sec.clamp(0.0, self.total_duration());
        self.last_auto_paused_cue = None;
        if self.current_video_path.is_some()
            && let Some(mpv) = &self.mpv
        {
            mpv.seek_absolute(clamped);
        } else {
            self.demo_time_sec = clamped;
        }
    }

    fn jump_to_cue(&mut self, cue_idx: usize) {
        if let Some(t) = self.jp_track.cue_video_start(cue_idx) {
            self.seek_to(t + 0.02);
            self.set_paused(false);
        }
    }

    fn record_watch_progress(&mut self) {
        let Some(key) = self.current_media_key.clone() else {
            return;
        };
        let dur = self.total_duration();
        let pos = self.current_time();
        if dur <= 1.0 {
            return;
        }
        if self.jp_track.is_external && !self.jp_track.cues.is_empty() {
            if self.jp_track.offset_sec.abs() > 0.01 {
                self.settings.sub_offsets.insert(key.clone(), self.jp_track.offset_sec);
            } else {
                self.settings.sub_offsets.remove(&key);
            }
        }
        self.settings.watch_history.insert(
            key,
            WatchEntry {
                pos_sec: pos,
                duration_sec: dur,
                updated_at: now_unix_secs(),
            },
        );
        self.save_settings();
    }

    /// Starts streaming `episode` of `anime`: find a torrent, connect, then play over loopback HTTP.
    /// Plays a file from the disk. A subtitle file next to it (same name, `.ja`/`.jp` or not) is picked up like an online one.
    fn open_local_video(&mut self, video: PathBuf, subtitle: Option<PathBuf>) {
        let title = video.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Vidéo".into());
        let key = format!("local:{}", video.display());
        self.load_stream_url(video.to_string_lossy().into_owned(), key, title);
        let sub = subtitle.or_else(|| neighbour_subtitle(&video));
        if let Some(sub) = sub {
            self.pending_auto_sub = Some((sub, "fichier à côté de la vidéo".into()));
        }
    }

    fn begin_stream(&mut self, ctx: &egui::Context, anime: CatalogAnime, episode: u32) {
        if self.mpv.is_none() {
            self.show_toast("Installe d'abord libmpv-2.dll pour lire des vidéos.");
            return;
        }
        if self.stream.is_loading() {
            self.show_toast("Un épisode est déjà en cours de chargement…");
            return;
        }
        self.record_watch_progress();
        self.view = AppView::Player;
        self.stream.play_episode(ctx, anime, episode);
    }

    /// The stream URL is ready: hand it to libmpv and reset per-video state.
    fn load_stream_url(&mut self, url: String, key: String, title: String) {
        let Some(mpv) = &self.mpv else { return };
        match mpv.load_url(&url) {
            Ok(()) => {
                mpv.set_secondary_sub_track(None);
                mpv.set_volume(self.settings.volume);
                mpv.set_speed(self.settings.speed);

                self.pending_resume_seek_sec = self
                    .settings
                    .watch_history
                    .get(&key)
                    .filter(|w| w.pos_sec > 5.0 && !w.is_finished())
                    .map(|w| w.pos_sec);

                self.current_video_path = Some(PathBuf::from(url));
                self.current_media_key = Some(key);
                self.current_title = title;
                self.view = AppView::Player;
                self.tracks.clear();
                self.auto_selected_sub_for_current_video = false;
                self.mkv_has_no_jp_subs = false;
                self.selected_audio_id = None;
                self.selected_emb_jp_id = None;
                self.live_embedded_primary.clear();
                self.pending_auto_sub = None;
                self.classic = ClassicSub::default();
                self.trans_track = TransTrack::default();
                self.quick_sync_done_for = None;
                self.sync_original_offset = None;
                self.sync_confirm = None;
                self.preroll = None;
                self.sync_requested = false;
                self.refsync = RefSync::default();
                self.sub_source.clear();
                self.sync_status.clear();
                self.quick_sync_rx = None;
                self.quick_sync_next_try = 0.0;
                self.quick_sync_tries = 0;
                self.current_sub_path = None;
                self.jp_track = SubtitleTrack {
                    title: "Sous-titres japonais".to_string(),
                    cues: Vec::new(),
                    offset_sec: 0.0,
                    is_demo: false,
                    is_external: false,
                };
                self.line_cache.clear();
                self.active_word = None;
                self.last_auto_paused_cue = None;
            }
            Err(e) => self.show_toast(format!("Impossible d'ouvrir le flux : {e}")),
        }
    }

    fn handle_stream_events(&mut self, ctx: &egui::Context, dt: f64) {
        let key = self.settings.jimaku_api_key.clone();
        for ev in self.stream.poll(ctx, dt, &key) {
            match ev {
                StreamEvent::Ready { url, key, title } => {
                    if let Some(now) = &self.stream.now {
                        StreamState::push_recent(&mut self.settings, &now.anime, now.episode);
                        self.save_settings();
                    }
                    self.load_stream_url(url, key, title);
                }
                StreamEvent::Toast(msg) => self.show_toast(msg),
                StreamEvent::Subtitle(path, source) => self.pending_auto_sub = Some((path, source)),
                StreamEvent::LangSubtitle(path) => {
                    match SubtitleTrack::from_file(&path) {
                        Ok(track) if !track.is_empty() => {
                            self.classic.track = Some(track);
                            self.classic.source = ClassicSource::Sidecar;
                        }
                        _ => self.classic.source = ClassicSource::Machine,
                    }
                }
            }
        }

        // An automatically found subtitle is used only when the video has no embedded JP track.
        if self.pending_auto_sub.is_some()
            && self.auto_selected_sub_for_current_video
            && self.current_video_path.is_some()
        {
            let (path, source) = self.pending_auto_sub.take().unwrap();
            if self.mkv_has_no_jp_subs || self.jp_track.cues.is_empty() && self.selected_emb_jp_id.is_none() {
                let key = self.current_media_key.clone().unwrap_or_default();
                // a previous deep sync of this episode wins over the raw download
                let synced = self.settings.synced_subs.get(&key).filter(|p| p.exists()).cloned();
                let used_synced = synced.is_some();
                self.load_sub_file(synced.unwrap_or(path));
                self.sub_source = source.clone();
                if used_synced {
                    self.sync_status = "ton ancien décalage".into();
                    self.quick_sync_done_for = Some(key.clone());
                    self.show_toast(format!("Sous-titres japonais chargés ({source}) — ton ancien décalage est restauré"));
                } else {
                    if let Some(off) = self.settings.sub_offsets.get(&key).copied() {
                        self.jp_track.offset_sec = off;
                        self.sync_status = "décalage mémorisé".into();
                        self.quick_sync_done_for = Some(key.clone());
                    }
                    self.show_toast(format!("Sous-titres japonais chargés ({source})"));
                }
            }
        }

        if let Some((anime, ep)) = self.pending_play.take() {
            self.begin_stream(ctx, anime, ep);
        }
        let dropped: Option<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| Some(f.path().to_path_buf())));
        if let Some(p) = dropped {
            self.pending_open = Some((p, None));
        }
        if self.mpv.is_some()
            && let Some((video, sub)) = self.pending_open.take()
        {
            self.open_local_video(video, sub);
        }
    }

    fn translation_lang(&self) -> &'static str {
        match self.settings.dict_language {
            DictLanguage::English => "en",
            DictLanguage::French => "fr",
            DictLanguage::Spanish => "es",
            DictLanguage::German => "de",
            DictLanguage::Russian => "ru",
        }
    }

    fn translation_key(&self, text: &str) -> String {
        Self::translation_key_for(self.translation_lang(), text)
    }

    fn translation_key_for(lang: &str, text: &str) -> String {
        format!("{lang}|{}", text.trim())
    }

    /// Starts translating a sentence in the background (no-op if known or already running).
    fn request_translation(&mut self, ctx: &egui::Context, text: &str) {
        let lang = self.translation_lang();
        self.request_translation_to(ctx, text, lang);
    }

    fn request_translation_to(&mut self, ctx: &egui::Context, text: &str, lang: &'static str) {
        let text = text.trim();
        if text.is_empty() || !contains_japanese(text) || self.trans_inflight >= 6 {
            return;
        }
        let key = Self::translation_key_for(lang, text);
        if self.translations.contains_key(&key) {
            return;
        }
        self.translations.insert(key.clone(), TransState::Pending);
        self.trans_inflight += 1;
        let (tx, ctx, text) = (self.trans_tx.clone(), ctx.clone(), text.to_string());
        thread::spawn(move || {
            let res = mirukana_sub_engine::translate::translate_ja(&text, lang).map_err(|e| e.to_string());
            let _ = tx.send((key, res));
            ctx.request_repaint();
        });
    }

    fn poll_translations(&mut self) {
        while let Ok((key, res)) = self.trans_rx.try_recv() {
            self.trans_inflight = self.trans_inflight.saturating_sub(1);
            self.translations.insert(
                key,
                match res {
                    Ok(t) => TransState::Ready(t),
                    Err(e) => TransState::Failed(e),
                },
            );
        }
        if self.translations.len() > 600 {
            self.translations.retain(|_, v| matches!(v, TransState::Ready(_)));
            if self.translations.len() > 600 {
                self.translations.clear();
            }
        }
    }

    /// Aligns the external Japanese subtitles on a text track of the video (English preferred):
    /// its lines are collected while playing, then correlated with the Japanese lines.
    fn update_ref_sync(&mut self) {
        const BIN: f64 = 0.2;
        if !self.sync_requested {
            return;
        }
        if !self.settings.sub_lang.is_japanese() {
            return; // the secondary slot is used by the classic subtitle line
        }
        let Some(key) = self.current_media_key.clone() else { return };
        if self.refsync.key.as_ref() != Some(&key) {
            self.refsync = RefSync { key: Some(key.clone()), ..Default::default() };
        }
        if self.refsync.done
            || self.refsync.gave_up
            || !self.jp_track.is_external
            || self.jp_track.cues.is_empty()
            || !self.auto_selected_sub_for_current_video
        {
            return;
        }

        if self.refsync.track_id.is_none() {
            let pick = self
                .tracks
                .iter()
                .filter(|t| t.track_type == "sub" && !t.is_bitmap_sub() && !t.is_signs_only() && !t.is_japanese_lang())
                .min_by_key(|t| !t.is_english_lang())
                .map(|t| t.id);
            match pick {
                Some(id) => {
                    if let Some(mpv) = &self.mpv {
                        mpv.set_secondary_sub_track(Some(id));
                    }
                    self.refsync.track_id = Some(id);
                    self.refsync.next_check_at = 300;
                    if self.sync_status.is_empty() {
                        self.sync_status = "vérification avec les sous-titres de la vidéo…".into();
                    }
                }
                None => {
                    self.refsync.gave_up = true;
                    return;
                }
            }
        }

        // sample: mark what we watch, collect the reference lines
        if self.is_paused() {
            return;
        }
        let now = self.current_time();
        let bin = (now / BIN).floor().max(0.0) as usize;
        if bin < 20_000 {
            if self.refsync.observed.len() <= bin {
                self.refsync.observed.resize(bin + 1, false);
            }
            // a jump (seek) must not mark the gap as watched: only the current bin
            if !self.refsync.observed[bin] {
                self.refsync.observed[bin] = true;
                self.refsync.watched += 1;
            }
        }
        self.refsync.last_now = now;
        let (text, start, end) = self.last_secondary.clone();
        if let (true, Some(s), Some(e)) = (!strip_subtitle_tags(&text).trim().is_empty(), start, end)
            && e > s
            && self.refsync.cues.last().is_none_or(|&(ls, le)| (ls - s).abs() > 0.05 || (le - e).abs() > 0.05)
        {
            self.refsync.cues.push((s, e));
        }

        if self.refsync.watched < self.refsync.next_check_at {
            return;
        }
        self.refsync.next_check_at = self.refsync.watched + 100; // every ~20 s of watching
        self.refsync.attempts += 1;
        let est = estimate_offset_vs_reference(
            &self.jp_track,
            &self.refsync.cues,
            &self.refsync.observed,
            BIN,
            120.0,
        );
        match est {
            Some(e) if self.consider_shift(&e, "la piste de la vidéo", 4.5) => {
                self.refsync.done = true;
                self.quick_sync_done_for = Some(key);
            }
            _ => {
                if self.refsync.attempts >= 6 {
                    self.refsync.gave_up = true;
                    if self.sync_status.starts_with("vérification") {
                        self.sync_status = "vérification non concluante".into();
                    }
                }
            }
        }
    }

    /// Applies an automatic offset estimate under "do no harm" rules. Returns `true` when the
    /// estimate was conclusive (applied, or the subtitles are already in sync).
    fn consider_shift(&mut self, est: &OffsetEstimate, label: &str, min_conf: f32) -> bool {
        if est.confidence < min_conf || est.cues_in_window < 6 {
            return false;
        }
        if est.shift_sec.abs() < 0.3 {
            self.sync_status = format!("vérifié avec {label} : synchronisé");
            return true;
        }
        // must clearly beat "leave it where it is"
        if !est.is_clear_improvement(min_conf) {
            return false;
        }
        // a big shift needs a second opinion
        if est.shift_sec.abs() >= 3.0 && !est.confirmed {
            match self.sync_confirm {
                Some(prev) if (prev - est.shift_sec).abs() <= 0.5 => {}
                _ => {
                    self.sync_confirm = Some(est.shift_sec);
                    return false;
                }
            }
        }
        if self.sync_original_offset.is_none() {
            self.sync_original_offset = Some(self.jp_track.offset_sec);
        }
        self.jp_track.offset_sec += est.shift_sec;
        self.line_cache.clear();
        self.show_toast(format!("Sous-titres alignés sur {label} ({:+.1} s) — Sous-titres ▸ Avancé pour annuler", est.shift_sec));
        self.sync_status = format!("aligné sur {label} ({:+.1} s)", est.shift_sec);
        true
    }

    /// Undo of the automatic alignment (More ▸ Reset sync).
    fn reset_auto_sync(&mut self) {
        if let Some(orig) = self.sync_original_offset.take() {
            self.jp_track.offset_sec = orig;
            self.line_cache.clear();
        }
        self.quick_sync_done_for = self.current_media_key.clone();
        self.refsync.done = true;
        self.sync_status = "synchronisation annulée".into();
        self.show_toast("Synchronisation des sous-titres annulée");
    }

    fn finish_preroll(&mut self) {
        if self.preroll.take().is_some()
            && let Some(mpv) = &self.mpv
        {
            mpv.set_paused(false);
        }
    }

    /// While the stream starts, the first seconds are held back (loading screen) so that the
    /// subtitles can be found and aligned before the first line is shown.
    fn drive_preroll(&mut self) {
        let Some(started) = self.preroll else { return };
        let key = self.current_media_key.clone();
        let elapsed = started.elapsed().as_secs_f32();
        let searching = self.stream.subtitle_search_running() || self.pending_auto_sub.is_some();
        let has_external = self.jp_track.is_external && !self.jp_track.cues.is_empty();
        let finished = elapsed > 20.0
            || (key.is_some() && self.quick_sync_done_for == key)
            || self.selected_emb_jp_id.is_some()
            || (!searching && !has_external && self.auto_selected_sub_for_current_video)
            // an audio attempt already ended without a result: do not keep the viewer waiting
            || (has_external && self.quick_sync_tries > 0 && self.quick_sync_rx.is_none());
        if finished {
            self.finish_preroll();
        }
    }

    /// Lightweight automatic alignment: once a couple of minutes are buffered, listens to that
    /// window only (not the whole episode) and corrects a constant subtitle offset.
    fn drive_quick_sync(&mut self, ctx: &egui::Context) {
        // receive
        if let Some(rx) = &self.quick_sync_rx
            && let Ok(res) = rx.try_recv()
        {
            self.quick_sync_rx = None;
            let key = self.current_media_key.clone().unwrap_or_default();
            match res {
                Ok(est) if self.consider_shift(&est, "l'audio", 4.0) => {
                    self.quick_sync_done_for = Some(key);
                }
                Ok(_) | Err(_) => {
                    // not conclusive (music, silence, few lines): try again later in the episode
                    self.quick_sync_tries += 1;
                    self.quick_sync_next_try = self.current_time() + 45.0;
                    self.sync_status = format!("vérification audio non concluante ({}/4)", self.quick_sync_tries);
                    if self.quick_sync_tries >= 4 {
                        self.quick_sync_done_for = Some(key);
                    }
                }
            }
        }

        // launch
        let Some(key) = self.current_media_key.clone() else { return };
        if !self.sync_requested
            || self.quick_sync_rx.is_some()
            || self.quick_sync_done_for.as_ref() == Some(&key)
            || !self.jp_track.is_external
            || self.jp_track.cues.is_empty()
            || self.current_video_path.is_none()
        {
            return;
        }
        let Some(mpv) = &self.mpv else { return };
        let cache_end = mpv.cache_end_sec();
        let now = self.current_time();
        let min_cache = if self.preroll.is_some() { 100.0 } else { 150.0 };
        if cache_end < min_cache || (self.quick_sync_tries > 0 && now < self.quick_sync_next_try) {
            return;
        }
        let window_end = cache_end;
        let window_start = (window_end - 150.0).max(0.0);
        let window_len = window_end - window_start;

        let (tx, rx) = mpsc::channel();
        self.quick_sync_rx = Some(rx);
        let video = self.current_video_path.clone().unwrap();
        let track = self.jp_track.clone();
        let audio_id = self.selected_audio_id;
        let egui_ctx = ctx.clone();
        thread::spawn(move || {
            let res = (|| -> anyhow::Result<OffsetEstimate> {
                let stamp = now_unix_secs();
                let wav = std::env::temp_dir().join(format!("mirukana_qsync_{stamp}.wav"));
                extract_audio_wav_standalone(&video, &wav, Some((window_start, window_end)), 8_000, audio_id)?;
                let spans = extract_speech_spans_from_wav_16le(&wav);
                let _ = std::fs::remove_file(&wav);
                estimate_offset_in_window_confirmed(&track, &spans?, window_start, window_len, 60.0)
                    .ok_or_else(|| anyhow::anyhow!("not enough speech to lock on"))
            })();
            let _ = tx.send(res.map_err(|e| e.to_string()));
            egui_ctx.request_repaint();
        });
    }

    /// Chooses the source of the classic subtitle line when the language or the video changes,
    /// and keeps the machine-translation pipeline fed.
    fn update_classic_subs(&mut self, ctx: &egui::Context) {
        let lang = self.settings.sub_lang;
        if lang.is_japanese() {
            if self.classic.source != ClassicSource::None || self.classic.resolved_for.is_some() {
                self.classic = ClassicSub::default();
                self.refsync.track_id = None;
                if let Some(mpv) = &self.mpv {
                    mpv.set_secondary_sub_track(None);
                }
                self.trans_track = TransTrack::default();
            }
            self.update_translation_track();
            return;
        }
        let Some(key) = self.current_media_key.clone() else { return };
        if !self.auto_selected_sub_for_current_video {
            return; // container tracks not analysed yet
        }

        if self.classic.resolved_for.as_ref() != Some(&(key.clone(), lang)) {
            self.classic = ClassicSub { resolved_for: Some((key, lang)), ..Default::default() };
            let embedded = self
                .tracks
                .iter()
                .find(|t| {
                    t.track_type == "sub" && lang.matches_track(t) && !t.is_bitmap_sub() && !t.is_signs_only()
                })
                .map(|t| t.id);
            if let Some(id) = embedded {
                if let Some(mpv) = &self.mpv {
                    mpv.set_secondary_sub_track(Some(id));
                }
                self.classic.source = ClassicSource::Embedded;
            } else {
                if let Some(mpv) = &self.mpv {
                    mpv.set_secondary_sub_track(None);
                }
                let sidecar = self
                    .stream
                    .torrent_sub_names()
                    .into_iter()
                    .find(|(_, name)| lang.matches_file_name(name));
                if let Some((idx, _)) = sidecar {
                    self.stream.fetch_torrent_sub_file(ctx, idx);
                    self.classic.source = ClassicSource::Fetching;
                } else {
                    self.classic.source = ClassicSource::Machine;
                }
            }
            let how = match self.classic.source {
                ClassicSource::Embedded => "depuis la vidéo",
                ClassicSource::Fetching => "depuis le torrent",
                _ => "traduit automatiquement",
            };
            self.show_toast(format!("Sous-titres : {} ({how})", lang.label().split(" (").next().unwrap_or("")));
        }

        // Machine translation: current Japanese line now, the next ones in advance.
        if self.classic.source == ClassicSource::Machine {
            let now = self.current_time();
            let code = lang.translate_code();
            let mut texts: Vec<String> = Vec::new();
            if let Some(c) = self.jp_track.active_cue_at(now) {
                texts.push(c.text.clone());
            } else if !self.live_embedded_primary.is_empty() {
                texts.push(self.live_embedded_primary.clone());
            }
            let mut idx = self.jp_track.next_index_at(now);
            for _ in 0..3 {
                let Some(i) = idx else { break };
                if let Some(c) = self.jp_track.cues.get(i) {
                    texts.push(c.text.clone());
                }
                idx = if i + 1 < self.jp_track.cues.len() { Some(i + 1) } else { None };
            }
            for t in texts {
                self.request_translation_to(ctx, &t, code);
            }
        }
    }

    /// Japanese mode: looks for a text track of the release in the translation language (French by default) and
    /// routes it to mpv's secondary slot; without one the translation line is machine-translated.
    fn update_translation_track(&mut self) {
        if !self.settings.show_translation || !self.auto_selected_sub_for_current_video || self.sync_requested {
            return;
        }
        let Some(key) = self.current_media_key.clone() else { return };
        let code = self.translation_lang();
        if self.trans_track.resolved_for.as_ref() == Some(&(key.clone(), code)) {
            return;
        }
        let lang = SubLang::ALL.iter().copied().find(|l| l.translate_code() == code).unwrap_or(SubLang::English);
        let embedded = self
            .tracks
            .iter()
            .find(|t| t.track_type == "sub" && lang.matches_track(t) && !t.is_bitmap_sub() && !t.is_signs_only())
            .map(|t| t.id);
        if let Some(mpv) = &self.mpv {
            mpv.set_secondary_sub_track(embedded);
        }
        self.trans_track = TransTrack { resolved_for: Some((key, code)), embedded };
        let how = if embedded.is_some() { "piste de la vidéo" } else { "traduction automatique" };
        self.show_toast(format!("Ligne de traduction : {} ({how})", lang.label().split(" (").next().unwrap_or("")));
    }

    /// What to show on the translation line for the Japanese line `text` (shown at the playhead).
    fn translation_view(&mut self, ctx: &egui::Context, text: &str) -> Option<TransState> {
        if self.trans_track.embedded.is_some() {
            let t = self.classic.embedded_text.replace("\\N", "\n");
            let t = t.trim();
            return (!t.is_empty()).then(|| TransState::Ready(t.to_string()));
        }
        let now = self.current_time();
        self.request_translation(ctx, text);
        if let Some(next) = self.jp_track.next_index_at(now)
            && let Some(cue) = self.jp_track.cues.get(next)
        {
            let next_text = cue.text.clone();
            self.request_translation(ctx, &next_text);
        }
        self.translations.get(&self.translation_key(text)).cloned()
    }

    /// The classic subtitle line to show right now.
    fn classic_text(&mut self) -> String {
        let now = self.current_time();
        match self.classic.source {
            ClassicSource::Embedded => self.classic.embedded_text.clone(),
            ClassicSource::Sidecar => self
                .classic
                .track
                .as_ref()
                .and_then(|t| t.active_cue_at(now))
                .map(|c| strip_subtitle_tags(&c.text))
                .unwrap_or_default(),
            ClassicSource::Machine => {
                let jp = if let Some(c) = self.jp_track.active_cue_at(now) {
                    c.text.clone()
                } else {
                    self.live_embedded_primary.clone()
                };
                if jp.trim().is_empty() {
                    return String::new();
                }
                let key = Self::translation_key_for(self.settings.sub_lang.translate_code(), &jp);
                match self.translations.get(&key) {
                    Some(TransState::Ready(t)) => t.clone(),
                    Some(TransState::Pending) => "…".to_string(),
                    _ => String::new(),
                }
            }
            _ => String::new(),
        }
    }

    /// Plain classic subtitles (every language except Japanese): outlined white text, no analysis.
    fn render_classic_overlay(&mut self, ui: &mut Ui, stage_rect: Rect) {
        let text = self.classic_text();
        let text = text.replace("\\N", "\n").replace("\\n", "\n");
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let is_fs = self.is_fullscreen(ui.ctx());
        let scale = self.settings.subtitle_scale.clamp(0.7, 1.6) * if is_fs { 1.28 } else { 1.0 };
        let max_w = (stage_rect.width() - 100.0).clamp(260.0, 1100.0);
        let mut job = egui::text::LayoutJob::single_section(
            text.to_string(),
            egui::TextFormat::simple(FontId::proportional(27.0 * scale), Color32::WHITE),
        );
        job.wrap.max_width = max_w;
        job.halign = Align::Center;
        let galley = ui.painter().layout_job(job);
        let bottom = stage_rect.max.y - if is_fs { 46.0 } else { 30.0 };
        // with a centered job the galley is anchored on its horizontal middle
        let pos = Pos2::new(stage_rect.center().x, bottom - galley.size().y);
        let painter = ui.ctx().layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("classic_sub")));
        paint_outlined_galley(&painter, pos, galley, Color32::WHITE, 2.0 * scale);
    }

    fn load_sub_file(&mut self, path: PathBuf) {
        match SubtitleTrack::from_file(&path) {
            Ok(track) => {
                let count = track.cues.len();
                if count == 0 {
                    self.show_toast("Aucune réplique trouvée dans ce fichier.");
                    return;
                }
                self.jp_track = track;
                self.current_sub_path = Some(path);
                self.mkv_has_no_jp_subs = false;
                self.live_embedded_primary.clear();
                if let Some(mpv) = &self.mpv {
                    mpv.set_primary_sub_track(None);
                }
                self.line_cache.clear();
                self.show_toast(format!("Sous-titres japonais chargés ({count} répliques)"));
            }
            Err(e) => self.show_toast(format!("Lecture du fichier de sous-titres impossible : {e}")),
        }
    }

    /// Runs 100% standalone offline Whisper transcription (zero Python required).
    fn start_whisper_jp_transcription(&mut self, ctx: &egui::Context) {
        if self.transcribe_rx.is_some() {
            return;
        }
        let Some(video_path) = self.current_video_path.clone() else {
            return;
        };

        let (tx, rx) = mpsc::channel();
        self.transcribe_rx = Some(rx);
        self.transcribe_status = Some(("Préparation de Whisper…".to_string(), 0));

        let whisper_dir = self.paths.whisper_dir();
        let model_choice = self.settings.whisper_model;
        let duration_sec = self.total_duration();
        let audio_id = self.selected_audio_id;
        let egui_ctx = ctx.clone();
        let out_srt = self.paths.sub_cache_dir().join(format!(
            "{}.ja.srt",
            self.current_media_key.clone().unwrap_or_else(|| "stream".into()).replace(':', "_")
        ));

        thread::spawn(move || {
            let res = run_standalone_whisper(
                &video_path,
                out_srt,
                &whisper_dir,
                model_choice,
                duration_sec,
                audio_id,
                &tx,
                &egui_ctx,
            );
            let _ = tx.send(TranscribeEvent::Finished(res.map_err(|e| e.to_string())));
            egui_ctx.request_repaint();
        });
    }

    /// Recalage automatique en 1 clic des sous-titres sur les voix du `.mkv` via `alass-core`.
    fn start_alass_autosync(&mut self, ctx: &egui::Context) {
        if self.alass_rx.is_some() {
            return;
        }
        let Some(video_path) = self.current_video_path.clone() else {
            self.show_toast("Ouvre d'abord une vidéo pour synchroniser ses sous-titres.");
            return;
        };
        if self.jp_track.cues.is_empty() {
            self.show_toast("Aucun sous-titre à synchroniser.");
            return;
        }

        let (tx, rx) = mpsc::channel();
        self.alass_rx = Some(rx);
        self.show_toast("⚡ Analyse de la parole et synchronisation (alass)…");

        let mut track_clone = self.jp_track.clone();
        let sub_path = self.current_sub_path.clone();
        let audio_id = self.selected_audio_id;
        let egui_ctx = ctx.clone();

        thread::spawn(move || {
            let res = (|| -> anyhow::Result<(SubtitleTrack, f64, Option<PathBuf>)> {
                let stamp = now_unix_secs();
                let tmp_wav = std::env::temp_dir().join(format!("mirukana_alass_{stamp}.wav"));
                extract_audio_wav_standalone(&video_path, &tmp_wav, None, 8_000, audio_id)?;
                let speech_spans = extract_speech_spans_from_wav_16le(&tmp_wav);
                let _ = std::fs::remove_file(&tmp_wav);

                let spans = speech_spans?;
                let median_shift = align_subtitle_track_to_spans(&mut track_clone, &spans)?;

                let saved_path = if let Some(orig) = sub_path {
                    let stem = orig
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("subs");
                    let out = orig.with_file_name(format!("{stem}.synced.srt"));
                    save_track_as_srt(&track_clone, &out)?;
                    Some(out)
                } else {
                    None
                };

                Ok((track_clone, median_shift, saved_path))
            })();

            let _ = tx.send(res.map_err(|e| e.to_string()));
            egui_ctx.request_repaint();
        });
    }

    fn open_online_subs_modal(&mut self, ctx: &egui::Context) {
        self.show_online_subs_modal = true;
        if self.online_query.is_empty()
            && let Some(now) = &self.stream.now
        {
            self.online_query = if now.anime.title_romaji.is_empty() { now.anime.display_title().to_string() } else { now.anime.title_romaji.clone() };
        }
        if self.online_catalog.is_empty() && self.online_rx.is_none() {
            let (tx, rx) = mpsc::channel();
            self.online_rx = Some(rx);
            self.online_busy = Some("Chargement du catalogue Kitsunekko…".to_string());
            let cache_path = self.paths.kitsunekko_cache_path();
            let egui_ctx = ctx.clone();
            thread::spawn(move || {
                let res = fetch_kitsunekko_index(Some(&cache_path)).map_err(|e| e.to_string());
                let _ = tx.send(OnlineSubEvent::Catalog(res));
                egui_ctx.request_repaint();
            });
        }
    }

    fn trigger_anki_vocab_sync(&mut self, ctx: &egui::Context) {
        if self.anki_sync_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.anki_sync_rx = Some(rx);
        self.show_toast("🔄 Import du vocabulaire connu depuis Anki…");

        let addr = self.anki_cfg.addr.clone();
        let db_path = self.paths.db_path();
        let egui_ctx = ctx.clone();

        thread::spawn(move || {
            let res = (|| -> anyhow::Result<(usize, usize)> {
                let client = AnkiClient::new(&addr);
                let (known, learning) = client.fetch_known_words_from_anki()?;
                let mut bg_db = JpDatabase::open(&db_path)?;
                bg_db.sync_anki_known_and_learning(&known, &learning)
            })();
            let _ = tx.send(res.map_err(|e| e.to_string()));
            egui_ctx.request_repaint();
        });
    }

    fn analyze_line(&mut self, text: &str) -> CachedLine {
        if let Some(cached) = self.line_cache.get(text) {
            return cached.clone();
        }
        let tokens = if contains_japanese(text) {
            let raw = self
                .tokenizer
                .as_ref()
                .and_then(|t| t.tokenize(text).ok())
                .unwrap_or_default();
            // fuse pieces IPADIC cut apart (compounds, でもっ, なんでも…) using JMdict
            self.db.merge_dictionary_compounds(raw)
        } else {
            Vec::new()
        };
        let score = self.db.score_sentence(&tokens);
        let entry = CachedLine { tokens, score };
        self.line_cache.insert(text.to_string(), entry.clone());
        entry
    }

    fn compute_episode_coverage(&mut self) -> EpisodeCoverage {
        let cues = self.jp_track.cues.clone();
        let mut cov = EpisodeCoverage::default();
        let mut uniq_unknown = HashSet::new();

        for cue in &cues {
            let analyzed = self.analyze_line(&cue.text);
            cov.total_content_occurrences += analyzed.score.content_words;
            cov.known_occurrences += analyzed.score.known_words;
            if analyzed.score.is_i_plus_one {
                cov.i_plus_one_cues += 1;
            }
            for u in &analyzed.score.unknown_words {
                uniq_unknown.insert(u.clone());
            }
        }
        cov.unique_unknown = uniq_unknown.len();
        cov
    }

    fn invalidate_scores(&mut self) {
        for val in self.line_cache.values_mut() {
            val.score = self.db.score_sentence(&val.tokens);
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_msg = Some((msg.into(), 4.2));
    }

    fn trigger_libmpv_download(&mut self) {
        if self.dll_install_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.dll_install_rx = Some(rx);
        self.show_toast("Téléchargement de libmpv-2.dll…");

        thread::spawn(move || {
            let script = PathBuf::from("scripts/setup-libmpv.ps1");
            let status = Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                    script.to_str().unwrap_or("scripts/setup-libmpv.ps1"),
                ])
                .output();

            match status {
                Ok(out) if out.status.success() => {
                    let _ = tx.send(Ok("libmpv-2.dll installé !".to_string()));
                }
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                    let _ = tx.send(Err(stderr));
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                }
            }
        });
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let toggle_fs = ctx.input(|i| {
            i.key_pressed(Key::F11) || (i.modifiers.alt && i.key_pressed(Key::Enter))
        });
        if toggle_fs {
            self.toggle_fullscreen(ctx);
            return;
        }

        if ctx.egui_wants_keyboard_input() || self.view != AppView::Player {
            return;
        }

        let now = self.current_time();
        let mut seek_idx: Option<usize> = None;

        ctx.input(|i| {
            if i.key_pressed(Key::A) || i.key_pressed(Key::ArrowLeft) {
                seek_idx = self.jp_track.prev_index_at(now);
            } else if i.key_pressed(Key::D) || i.key_pressed(Key::ArrowRight) {
                seek_idx = self.jp_track.next_index_at(now);
            } else if i.key_pressed(Key::S) || i.key_pressed(Key::R) {
                seek_idx = self
                    .jp_track
                    .active_index_at(now)
                    .or_else(|| self.jp_track.prev_index_at(now));
            }
        });

        if ctx.input(|i| i.key_pressed(Key::Space)) {
            self.toggle_pause();
        }
        if ctx.input(|i| i.key_pressed(Key::F)) {
            self.settings.show_furigana = !self.settings.show_furigana;
            self.save_settings();
        }
        if ctx.input(|i| i.key_pressed(Key::P)) {
            self.settings.auto_pause_line_end = !self.settings.auto_pause_line_end;
            self.save_settings();
            let state = if self.settings.auto_pause_line_end {
                "activée"
            } else {
                "désactivée"
            };
            self.show_toast(format!("Pause en fin de réplique {state}"));
        }
        if ctx.input(|i| i.key_pressed(Key::Z)) {
            self.zoom_fill = !self.zoom_fill;
            if let Some(mpv) = &self.mpv {
                mpv.set_panscan(if self.zoom_fill { 1.0 } else { 0.0 });
            }
            self.show_toast(if self.zoom_fill {
                "Image agrandie pour remplir l'écran (Z)"
            } else {
                "Format d'origine rétabli (Z)"
            });
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            if self.active_word.is_some() {
                self.active_word = None;
            } else if self.is_fullscreen(ctx) {
                self.set_fullscreen(ctx, false);
            }
        }

        if let Some(idx) = seek_idx {
            self.jump_to_cue(idx);
        }
    }

    fn tick_timers_and_mpv(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let dt = ctx.input(|i| i.stable_dt as f64).min(0.1);
        let screen = ctx.content_rect();

        // Transition Plein écran
        let fs = self.is_fullscreen(ctx);
        if fs != self.was_fullscreen {
            if fs {
                self.pre_fullscreen_transcript = self.show_transcript;
                self.show_transcript = false;
            } else {
                self.show_transcript = self.pre_fullscreen_transcript;
            }
            self.was_fullscreen = fs;
            self.mouse_idle_sec = 0.0;
            self.fs_hover_dock = false;
        }

        // Détection stricte du dock plein écran : uniquement sur les 6 derniers pixels du bas
        let ptr_pos = ctx.input(|i| i.pointer.hover_pos());
        if fs {
            if let Some(p) = ptr_pos {
                if p.y >= screen.max.y - 6.0 {
                    self.fs_hover_dock = true;
                } else if p.y < screen.max.y - 54.0 {
                    self.fs_hover_dock = false;
                }
            } else {
                self.fs_hover_dock = false;
            }
        } else {
            self.fs_hover_dock = false;
        }

        if ptr_pos != self.last_pointer_pos || ctx.input(|i| i.pointer.any_down()) {
            self.last_pointer_pos = ptr_pos;
            self.mouse_idle_sec = 0.0;
        } else if fs && !self.is_paused() && self.active_word.is_none() && !self.fs_hover_dock {
            self.mouse_idle_sec += dt;
            if self.mouse_idle_sec < 2.2 {
                ctx.request_repaint();
            }
        }

        // Toast
        if let Some((_, rem)) = &mut self.toast_msg {
            *rem -= dt;
            if *rem <= 0.0 {
                self.toast_msg = None;
            } else {
                ctx.request_repaint();
            }
        }

        // Fin d'importation JMdict + Kanjidic2 + Pitch Accents
        if let Some(rx) = &self.dict_import_rx
            && let Ok(res) = rx.try_recv()
        {
            self.dict_import_rx = None;
            match res {
                Ok((words, kanji)) => {
                    if let Ok(reopened) = JpDatabase::open(self.paths.db_path()) {
                        self.db = reopened;
                    }
                    self.show_toast(format!(
                        "Dictionnaire prêt : {words} entrées + {kanji} kanji !"
                    ));
                }
                Err(e) => self.show_toast(format!("Import de JMdict impossible : {e}")),
            }
        }

        // Fin de synchro Anki vocabulaire
        if let Some(rx) = &self.anki_sync_rx
            && let Ok(res) = rx.try_recv()
        {
            self.anki_sync_rx = None;
            match res {
                Ok((k, l)) => {
                    if let Ok(reopened) = JpDatabase::open(self.paths.db_path()) {
                        self.db = reopened;
                    }
                    self.invalidate_scores();
                    self.show_toast(format!(
                        "🔄 Anki synchronisé : {k} mots connus + {l} en cours !"
                    ));
                }
                Err(e) => self.show_toast(format!("Erreur de synchronisation Anki : {e}")),
            }
        }

        // Réception catalogue/fichiers Kitsunekko
        let mut downloaded_sub: Option<PathBuf> = None;
        let mut online_events = Vec::new();
        if let Some(rx) = &self.online_rx {
            while let Ok(ev) = rx.try_recv() {
                online_events.push(ev);
            }
        }
        for ev in online_events {
            self.online_busy = None;
            match ev {
                OnlineSubEvent::Catalog(Ok(dirs)) => {
                    self.online_catalog = dirs;
                }
                OnlineSubEvent::Catalog(Err(e)) => {
                    self.show_toast(format!("Kitsunekko indisponible : {e}"));
                }
                OnlineSubEvent::Files { title, res } => {
                    self.online_selected_dir_title = title;
                    match res {
                        Ok(files) => self.online_files = files,
                        Err(e) => self.show_toast(format!("Erreur de chargement des fichiers : {e}")),
                    }
                }
                OnlineSubEvent::Downloaded(Ok(paths)) => {
                    if let Some(first) = paths.first().cloned() {
                        downloaded_sub = Some(first);
                    }
                    self.show_toast(format!(
                        "✓ {} fichier(s) de sous-titres téléchargé(s) !",
                        paths.len()
                    ));
                }
                OnlineSubEvent::Downloaded(Err(e)) => {
                    self.show_toast(format!("Téléchargement impossible : {e}"));
                }
            }
        }
        if let Some(p) = downloaded_sub {
            self.load_sub_file(p);
            self.show_online_subs_modal = false;
        }

        self.handle_stream_events(ctx, dt);
        self.poll_translations();
        self.update_classic_subs(ctx);
        self.drive_preroll();
        self.drive_quick_sync(ctx);
        self.update_ref_sync();

        // Réception recalage alass-core
        if let Some(rx) = &self.alass_rx
            && let Ok(res) = rx.try_recv()
        {
            self.alass_rx = None;
            match res {
                Ok((aligned_track, median_shift, saved_path)) => {
                    self.jp_track = aligned_track;
                    if let Some(sp) = saved_path {
                        if let Some(key) = self.current_media_key.clone() {
                            self.settings.synced_subs.insert(key.clone(), sp.clone());
                            self.settings.sub_offsets.remove(&key);
                            self.quick_sync_done_for = Some(key);
                            self.refsync.done = true;
                            self.sync_status = "synchronisation profonde".into();
                            self.save_settings();
                        }
                        self.current_sub_path = Some(sp);
                    }
                    self.line_cache.clear();
                    self.show_toast(format!(
                        "⚡ Sous-titres synchronisés (décalage médian : {median_shift:+.1} s) !"
                    ));
                }
                Err(e) => self.show_toast(format!("Synchronisation automatique impossible : {e}")),
            }
        }

        // Progression Whisper autonome
        let mut finished_srt: Option<Result<PathBuf, String>> = None;
        let mut live_srt_reload: Option<PathBuf> = None;
        if let Some(rx) = &self.transcribe_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    TranscribeEvent::Status(st) => {
                        let pct = self.transcribe_status.as_ref().map(|(_, p)| *p).unwrap_or(0);
                        self.transcribe_status = Some((st, pct));
                    }
                    TranscribeEvent::Progress { pct, out_srt } => {
                        self.transcribe_status =
                            Some((format!("Transcription de l'audio japonais ({pct} %)…"), pct));
                        live_srt_reload = Some(out_srt);
                    }
                    TranscribeEvent::Finished(res) => finished_srt = Some(res),
                }
            }
        }
        if let Some(srt_path) = live_srt_reload
            && let Ok(track) = SubtitleTrack::from_file(&srt_path)
            && !track.is_empty()
        {
            self.jp_track = track;
            self.current_sub_path = Some(srt_path);
            self.mkv_has_no_jp_subs = false;
        }
        if let Some(res) = finished_srt {
            self.transcribe_rx = None;
            self.transcribe_status = None;
            match res {
                Ok(srt_path) => {
                    self.load_sub_file(srt_path);
                    self.show_toast("Transcription japonaise terminée et enregistrée (.ja.srt) !");
                }
                Err(e) => {
                    let short: String = e.chars().take(160).collect();
                    self.show_toast(format!("Erreur Whisper : {short}"));
                }
            }
        }

        // Fin installation libmpv
        if let Some(rx) = &self.dll_install_rx
            && let Ok(res) = rx.try_recv()
        {
            self.dll_install_rx = None;
            match res {
                Ok(msg) => {
                    self.show_toast(msg);
                    self.try_init_mpv(ctx, frame);
                }
                Err(err) => self.show_toast(format!("Téléchargement de libmpv impossible : {err}")),
            }
        }

        // Horloge Démo
        if self.current_video_path.is_none() && self.demo_playing {
            self.demo_time_sec += dt * self.settings.speed;
            if self.demo_time_sec >= self.demo_duration_sec {
                self.demo_time_sec = 0.0;
            }
            ctx.request_repaint();
        }

        // Synchronisation stricte 100 % Japonaise sur le .mkv + reprise de lecture + sauvegarde périodique
        if self.current_video_path.is_some() {
            let now = self.current_time();
            let dur = self.total_duration();
            let mut no_jp_notice = false;

            if let Some(resume_pos) = self.pending_resume_seek_sec
                && dur > 10.0
                && resume_pos < dur - 5.0
                && let Some(mpv) = &self.mpv
            {
                mpv.seek_absolute(resume_pos);
                self.pending_resume_seek_sec = None;
                self.show_toast(format!("▶ Reprise à {}", format_time(resume_pos)));
            }

            if !self.is_paused() {
                self.last_watch_save_elapsed += dt;
                if self.last_watch_save_elapsed >= 3.0 {
                    self.last_watch_save_elapsed = 0.0;
                    self.record_watch_progress();
                }
            }

            let look = self.sub_look();
            if let Some(mpv) = self.mpv.as_mut() {
                self.tracks = mpv.tracks();

                let audio_tracks: Vec<_> = self
                    .tracks
                    .iter()
                    .filter(|t| t.track_type == "audio")
                    .cloned()
                    .collect();

                let sub_tracks: Vec<_> = self
                    .tracks
                    .iter()
                    .filter(|t| t.track_type == "sub")
                    .cloned()
                    .collect();

                if !self.tracks.is_empty()
                    && !self.auto_selected_sub_for_current_video
                    && (!sub_tracks.is_empty() || now > 0.4 || self.preroll.is_some())
                {
                    self.auto_selected_sub_for_current_video = true;

                    if let Some(jp_aud) = audio_tracks.iter().find(|t| t.is_japanese_lang()) {
                        self.selected_audio_id = Some(jp_aud.id);
                        mpv.set_audio_track(jp_aud.id);
                    } else if let Some(sel_aud) =
                        audio_tracks.iter().find(|t| t.selected).or(audio_tracks.first())
                    {
                        self.selected_audio_id = Some(sel_aud.id);
                    }

                    if !self.jp_track.is_external {
                        let jp_sub = sub_tracks
                            .iter()
                            .find(|t| {
                                t.is_japanese_lang() && !t.is_bitmap_sub() && !t.is_signs_only()
                            })
                            .or_else(|| {
                                sub_tracks
                                    .iter()
                                    .find(|t| t.is_japanese_lang() && !t.is_bitmap_sub())
                            })
                            .or_else(|| sub_tracks.iter().find(|t| t.is_japanese_lang()));

                        if let Some(chosen) = jp_sub {
                            self.selected_emb_jp_id = Some(chosen.id);
                            self.mkv_has_no_jp_subs = false;
                            mpv.set_primary_sub_track(Some(chosen.id));
                        } else {
                            self.selected_emb_jp_id = None;
                            self.mkv_has_no_jp_subs = true;
                            mpv.set_primary_sub_track(None);
                            no_jp_notice = true;
                        }
                    } else {
                        mpv.set_primary_sub_track(None);
                    }
                }

                let selected_is_bitmap = !self.jp_track.is_external
                    && self
                        .selected_emb_jp_id
                        .and_then(|id| sub_tracks.iter().find(|t| t.id == id))
                        .is_some_and(|t| t.is_bitmap_sub());
                // Official subtitles: the external Japanese file is given to mpv, which paints it as authored; the hidden probe
                // measures where, so the words stay clickable. Anything else keeps the previous behaviour.
                let official_wanted = self.settings.official_subs
                    && self.settings.sub_lang.is_japanese()
                    && self.jp_track.is_external
                    && !self.jp_track.cues.is_empty()
                    && self.current_sub_path.is_some();
                if official_wanted && let Some(src) = self.current_sub_path.clone() {
                    let aspect = mpv.video_aspect();
                    // the video's size is known a moment after loading: until then nothing is measured
                    let size = mpv.video_size().unwrap_or((0, 0));
                    mpv.set_official_look(look.options());
                    if let Some(copy) = (size.0 > 0).then(|| self.official.ensure(&self.jp_track, &src, aspect, size, look, &self.paths.sub_cache_dir())).flatten() {
                        if let Err(e) = mpv.add_subtitle_file(&copy) {
                            self.official.error = Some(e.to_string());
                        }
                        self.official.applied_delay = f64::NAN;
                        self.official.sid_retry_in = 0;
                    }
                    // another part of the application may have deselected the track (embedded-track auto choice): put it back
                    if self.auto_selected_sub_for_current_video && mpv.current_sid().is_none() {
                        if self.official.sid_retry_in == 0 {
                            if let Some(copy) = self.official.mpv_file.clone() {
                                let _ = mpv.add_subtitle_file(&copy);
                            }
                            self.official.sid_retry_in = 30;
                        } else {
                            self.official.sid_retry_in -= 1;
                        }
                    }
                    let delay = self.jp_track.offset_sec;
                    if self.official.applied_delay.is_nan() || (self.official.applied_delay - delay).abs() > 1e-6 {
                        mpv.set_sub_delay(delay);
                        self.official.applied_delay = delay;
                    }
                    let playhead = self.jp_track.active_index_at(now).or_else(|| self.jp_track.next_index_at(now));
                    self.official.tick(playhead);
                    self.official_fallback = self.jp_track.active_index_at(now).is_some_and(|i| matches!(self.official.ink(i), Some(None)));
                    mpv.set_sub_draw_mode(if self.official_fallback { SubDrawMode::Hidden } else { SubDrawMode::Official });
                } else {
                    self.official_fallback = false;
                    if self.official.mpv_file.is_some() {
                        self.official.reset();
                    }
                    mpv.set_native_bitmap_sub_mode(selected_is_bitmap);
                }

                let live = mpv.poll_embedded_subs();
                self.classic.embedded_text = strip_subtitle_tags(&live.secondary_text);
                self.last_secondary = (live.secondary_text.clone(), live.secondary_start, live.secondary_end);
                let clean_primary = strip_subtitle_tags(&live.primary_text);
                if contains_japanese(&clean_primary) {
                    self.live_embedded_primary = clean_primary;
                    if !self.jp_track.is_external {
                        self.jp_track.upsert_live_cue(
                            live.primary_start,
                            live.primary_end,
                            now,
                            &live.primary_text,
                        );
                    }
                } else {
                    self.live_embedded_primary.clear();
                }
            }

            if no_jp_notice {
                self.show_toast(
                    "Pas de sous-titres japonais dans ce flux : recherche en ligne automatique…",
                );
            }
        }

        // Auto-Pause en fin de phrase
        if self.settings.auto_pause_line_end && !self.is_paused() {
            let now = self.current_time();
            if let Some(idx) = self.jp_track.active_index_at(now)
                && self.last_auto_paused_cue != Some(idx)
                && let Some(cue) = self.jp_track.cues.get(idx)
            {
                let end_video = cue.end_sec + self.jp_track.offset_sec;
                if now >= end_video - 0.06 {
                    self.set_paused(true);
                    self.last_auto_paused_cue = Some(idx);
                }
            }
        }
    }

    fn render_top_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let is_fs = self.is_fullscreen(&ctx);
        let mut go_browse = false;
        let mut open_online = false;
        let mut start_whisper = false;
        let mut start_sync = false;
        let mut retry_subs = false;
        let mut reset_sync = false;
        let mut settings_dirty = false;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;

            if ui
                .add(Button::new(RichText::new("‹  Parcourir").strong()).corner_radius(CornerRadius::same(16)))
                .on_hover_text("Retour au catalogue")
                .clicked()
            {
                go_browse = true;
            }

            let title = if self.current_title.is_empty() {
                "見る仮名 Mirukana".to_string()
            } else {
                self.current_title.clone()
            };
            ui.label(RichText::new(title).strong().size(16.0).color(TEXT_MAIN));

            if let Some(hud) = self.stream.hud_text() {
                ui.label(RichText::new(hud).size(12.0).color(TEXT_MUTED));
            }
            if self.settings.sub_lang.is_japanese() && self.jp_track.is_external && !self.sub_source.is_empty() {
                let off = self.jp_track.offset_sec;
                let mut label = format!("Sous-titres JP : {}", self.sub_source);
                if off.abs() >= 0.05 {
                    label.push_str(&format!(" · {off:+.1} s"));
                }
                if !self.sync_status.is_empty() {
                    label.push_str(&format!(" · {}", self.sync_status));
                }
                ui.label(RichText::new(label).size(12.0).color(TEXT_MUTED));
            }

            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button(if is_fs { "Quitter le plein écran" } else { "Plein écran" })
                    .on_hover_text("F11 ou double-clic sur la vidéo")
                    .clicked()
                {
                    self.toggle_fullscreen(&ctx);
                }

                ui.menu_button("Réglages  ▾", |ui| {
                    ui.set_min_width(300.0);
                    ui.label(RichText::new("Lecture").size(12.0).color(TEXT_MUTED));
                    if ui
                        .checkbox(&mut self.settings.pause_on_word_hover, "Pause quand je survole un mot")
                        .on_hover_text("La vidéo se met en pause dès que la souris touche un mot du sous-titre, et reprend quand elle le quitte.")
                        .changed()
                    {
                        settings_dirty = true;
                    }
                    if ui
                        .checkbox(&mut self.settings.auto_pause_line_end, "Pause à la fin de chaque réplique (P)")
                        .on_hover_text("Pratique pour réécouter ou chercher les mots un par un.")
                        .changed()
                    {
                        settings_dirty = true;
                    }
                    ui.separator();
                    ui.label(RichText::new("Sous-titres").size(12.0).color(TEXT_MUTED));
                    if ui
                        .checkbox(&mut self.settings.show_furigana, "Furigana (F)")
                        .on_hover_text("Affiche la lecture en kana au-dessus des kanji (dans le panneau de transcription et la fenêtre d'un mot).")
                        .changed()
                    {
                        settings_dirty = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label("Taille").on_hover_text("Taille du texte des sous-titres japonais.");
                        ui.spacing_mut().slider_width = 110.0;
                        if ui
                            .add_enabled(!self.settings.original_sub_style, egui::Slider::new(&mut self.settings.subtitle_scale, 0.7..=1.6).show_value(false))
                            .on_hover_text("Sans effet quand « style d'origine » est coché.")
                            .changed()
                        {
                            settings_dirty = true;
                        }
                    });
                    if ui
                        .checkbox(&mut self.settings.original_sub_style, "Style d'origine du fichier")
                        .on_hover_text("Décoché : un seul look sobre pour tous les fichiers (texte fin, taille modérée).\nCoché : le style du fichier, souvent gros et gras.")
                        .changed()
                    {
                        settings_dirty = true;
                    }
                    ui.separator();
                    ui.label(RichText::new("Traduction").size(12.0).color(TEXT_MUTED));
                    if ui
                        .checkbox(&mut self.settings.show_translation, "Ligne de traduction en bas de l'image")
                        .on_hover_text("Affiche la traduction sous le sous-titre japonais : la piste de la release si elle existe, sinon une traduction automatique.")
                        .changed()
                    {
                        settings_dirty = true;
                        self.trans_track = TransTrack::default();
                        if !self.settings.show_translation && let Some(mpv) = &self.mpv {
                            mpv.set_secondary_sub_track(None);
                        }
                    }
                    if self.settings.show_translation
                        && ui
                            .checkbox(&mut self.settings.translation_hover_only, "Seulement quand je survole le sous-titre")
                            .on_hover_text("La traduction reste cachée tant que la souris n'est pas sur le sous-titre : l'image reste propre.")
                            .changed()
                    {
                        settings_dirty = true;
                    }
                    ui.horizontal(|ui| {
                        // Plain buttons: a drop-down opened inside a menu is a separate popup, so the first click closed the
                        // whole menu and the language could never be changed.
                        ui.label("Langue du dictionnaire").on_hover_text("Langue des définitions et de la traduction automatique.");
                        for lang in DictLanguage::ALL {
                            if ui.selectable_label(self.settings.dict_language == lang, lang.short_label()).on_hover_text(lang.label()).clicked() {
                                self.settings.dict_language = lang;
                                self.trans_track = TransTrack::default();
                                settings_dirty = true;
                            }
                        }
                    });
                    ui.separator();
                    if ui
                        .checkbox(&mut self.show_transcript, "Panneau de transcription")
                        .on_hover_text("La liste de toutes les répliques, à droite de la vidéo.")
                        .changed()
                    {
                        ui.close();
                    }
                    if ui.button("Réglages Anki…").on_hover_text("Paquet, type de note et champs utilisés pour créer les cartes.").clicked() {
                        self.show_anki_modal = !self.show_anki_modal;
                        ui.close();
                    }
                    let dict_count = self.db.dict_entry_count();
                    ui.label(
                        RichText::new(if dict_count > 1000 {
                            format!("Dictionnaire : {} k entrées", dict_count / 1000)
                        } else {
                            "Dictionnaire en cours d'indexation…".to_string()
                        })
                        .size(11.5)
                        .color(TEXT_MUTED),
                    );
                });

                let mut lang_changed = false;
                ui.menu_button("Sous-titres  ▾", |ui| {
                    ui.set_min_width(260.0);
                    ui.label(RichText::new("Langue affichée").size(12.0).color(TEXT_MUTED));
                    ui.horizontal(|ui| {
                        // Inline buttons (a combo box inside a menu closes the menu on the first click)
                        let mut choices = vec![(SubLang::Japanese, "Japonais"), (SubLang::French, "Français"), (SubLang::English, "Anglais")];
                        if !choices.iter().any(|(l, _)| *l == self.settings.sub_lang) {
                            choices.push((self.settings.sub_lang, self.settings.sub_lang.short()));
                        }
                        for (l, name) in choices {
                            let tip = if l.is_japanese() {
                                "Sous-titres japonais cliquables : dictionnaire, furigana et cartes Anki."
                            } else {
                                "Sous-titres classiques, sans dictionnaire."
                            };
                            if ui.selectable_label(self.settings.sub_lang == l, name).on_hover_text(tip).clicked() {
                                self.settings.sub_lang = l;
                                lang_changed = true;
                            }
                        }
                    });
                    ui.separator();
                    if self.stream.now.is_some()
                        && ui
                            .button("Chercher à nouveau les sous-titres japonais")
                            .on_hover_text("Relance la recherche : torrent, Jimaku, AJATT, Kitsunekko.")
                            .clicked()
                    {
                        retry_subs = true;
                        ui.close();
                    }
                    if ui.button("Chercher en ligne…").on_hover_text("Choisir un fichier parmi Jimaku et Kitsunekko.").clicked() {
                        open_online = true;
                        ui.close();
                    }
                    if !self.tracks.is_empty() && ui.button("Pistes audio et sous-titres…").on_hover_text("Choisir la piste audio ou une piste de sous-titres intégrée à la vidéo.").clicked() {
                        self.show_tracks_modal = !self.show_tracks_modal;
                        ui.close();
                    }
                    if self.current_video_path.is_some() {
                        ui.separator();
                        ui.menu_button("Avancé", |ui| {
                            let transcribing = self.transcribe_rx.is_some();
                            if ui
                                .add_enabled(!transcribing, Button::new(if transcribing { "Whisper en cours…" } else { "Générer avec Whisper (hors ligne)" }))
                                .on_hover_text("Transcrit l'audio en japonais sur ton ordinateur quand aucun sous-titre n'existe. Lent.")
                                .clicked()
                            {
                                start_whisper = true;
                                ui.close();
                            }
                            if self.jp_track.is_external
                                && !self.jp_track.cues.is_empty()
                                && ui
                                    .add_enabled(!self.sync_requested, Button::new("Aligner sur l'audio"))
                                    .on_hover_text("Écoute l'audio pour recaler les sous-titres. Le décalage n'est appliqué que s'il est fiable.")
                                    .clicked()
                            {
                                self.sync_requested = true;
                                self.quick_sync_tries = 0;
                                self.quick_sync_done_for = None;
                                self.refsync = RefSync::default();
                                self.show_toast("Alignement des sous-titres sur l'audio… (appliqué seulement s'il est fiable)");
                                ui.close();
                            }
                            if !self.jp_track.cues.is_empty()
                                && ui
                                    .add_enabled(self.alass_rx.is_none(), Button::new("Synchronisation profonde (épisode entier)"))
                                    .on_hover_text("Plus lent, mais corrige aussi les décalages qui changent au fil de l'épisode.")
                                    .clicked()
                            {
                                start_sync = true;
                                ui.close();
                            }
                            if self.sync_original_offset.is_some()
                                && ui.button("Annuler la synchronisation automatique").on_hover_text("Revient au décalage d'origine.").clicked()
                            {
                                reset_sync = true;
                                ui.close();
                            }
                        });
                    }
                });
                if lang_changed {
                    settings_dirty = true;
                    self.classic.resolved_for = None;
                    if self.settings.sub_lang.is_japanese() {
                        self.show_toast("Sous-titres : 日本語 (dictionnaire, furigana et Anki)");
                    }
                }

                if self.stream.now.is_some() && ui.button("Sources").on_hover_text("Choisir une autre release torrent pour cet épisode").clicked() {
                    self.stream.show_sources = true;
                }
            });
        });

        if settings_dirty {
            self.save_settings();
        }
        if go_browse {
            self.view = AppView::Discover;
        }
        if open_online {
            self.open_online_subs_modal(&ctx);
        }
        if start_whisper {
            self.start_whisper_jp_transcription(&ctx);
        }
        if start_sync {
            self.start_alass_autosync(&ctx);
        }
        if reset_sync {
            self.reset_auto_sync();
        }
        if retry_subs {
            let key = self.settings.jimaku_api_key.clone();
            self.stream.retry_subtitles(&ctx, &key);
            self.show_toast("Recherche des sous-titres japonais…");
        }
    }

    fn render_bottom_transport(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let is_fs = self.is_fullscreen(&ctx);
        let now = self.current_time();
        let dur = self.total_duration();
        let paused = self.is_paused();
        let next_ep = self.stream.next_episode();

        ui.vertical(|ui| {
            let mut scrub = now;
            let slider = egui::Slider::new(&mut scrub, 0.0..=dur)
                .show_value(false)
                .trailing_fill(true);
            ui.spacing_mut().slider_width = ui.available_width();
            if ui.add(slider).changed() {
                self.seek_to(scrub);
            }

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                if ui
                    .button(
                        RichText::new(if paused { "▶ Lecture" } else { "⏸ Pause" })
                            .strong(),
                    )
                    .on_hover_text("Space")
                    .clicked()
                {
                    self.toggle_pause();
                }

                if ui.button("⏮ Précédent (A)").clicked()
                    && let Some(idx) = self.jp_track.prev_index_at(now)
                {
                    self.jump_to_cue(idx);
                }

                if ui.button("🔁 Réécouter (S)").clicked()
                    && let Some(idx) = self
                        .jp_track
                        .active_index_at(now)
                        .or_else(|| self.jp_track.prev_index_at(now))
                {
                    self.jump_to_cue(idx);
                }

                if ui.button("⏭ Suivant (D)").clicked()
                    && let Some(idx) = self.jp_track.next_index_at(now)
                {
                    self.jump_to_cue(idx);
                }

                if let Some(next) = next_ep
                    && ui
                        .button(RichText::new("⏭ Épisode suivant").color(ACCENT_GREEN))
                        .on_hover_text("Lancer l'épisode suivant")
                        .clicked()
                {
                    self.pending_play = Some(next);
                }

                ui.label(
                    RichText::new(format!("{} / {}", format_time(now), format_time(dur)))
                        .monospace()
                        .color(TEXT_MUTED),
                );

                if let Some((st, pct)) = &self.transcribe_status {
                    ui.separator();
                    ui.add(
                        ProgressBar::new(*pct as f32 / 100.0)
                            .desired_width(170.0)
                            .text(st.as_str()),
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .button(if is_fs { "🗗" } else { "⛶" })
                        .on_hover_text("Plein écran (F11 ou double-clic)")
                        .clicked()
                    {
                        self.toggle_fullscreen(&ctx);
                    }

                    ui.separator();

                    if ui.small_button("+0,2 s").on_hover_text("Les sous-titres apparaissent plus tard").clicked() {
                        self.jp_track.offset_sec += 0.2;
                    }
                    ui.label(
                        RichText::new(format!("Décalage {:+.1} s", self.jp_track.offset_sec))
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                    if ui.small_button("−0,2 s").on_hover_text("Les sous-titres apparaissent plus tôt").clicked() {
                        self.jp_track.offset_sec -= 0.2;
                    }

                    ui.separator();

                    ComboBox::from_id_salt("speed_box")
                        .selected_text(format!("{:.2}x", self.settings.speed))
                        .width(64.0)
                        .show_ui(ui, |ui| {
                            for spd in [0.6, 0.75, 0.9, 1.0, 1.15, 1.25, 1.5] {
                                if ui
                                    .selectable_label(
                                        (self.settings.speed - spd).abs() < 0.01,
                                        format!("{spd:.2}x"),
                                    )
                                    .clicked()
                                {
                                    self.settings.speed = spd;
                                    self.save_settings();
                                    if let Some(mpv) = &self.mpv {
                                        mpv.set_speed(spd);
                                    }
                                }
                            }
                        });

                    let mut vol = self.settings.volume;
                    ui.spacing_mut().slider_width = 76.0;
                    if ui
                        .add(
                            egui::Slider::new(&mut vol, 0.0..=120.0)
                                .text("🔊")
                                .show_value(false),
                        )
                        .changed()
                    {
                        self.settings.volume = vol;
                        self.save_settings();
                        if let Some(mpv) = &self.mpv {
                            mpv.set_volume(vol);
                        }
                    }
                });
            });
        });
    }

    /// Fine barre flottante translucide affichée uniquement en plein écran quand la souris
    /// touche les 6 tout derniers pixels du bas de l'écran (ne redimensionne jamais la vidéo).
    fn render_fullscreen_bottom_dock(&mut self, ctx: &egui::Context) {
        if !self.is_fullscreen(ctx) || !self.fs_hover_dock {
            return;
        }
        let screen = ctx.content_rect();
        let now = self.current_time();
        let dur = self.total_duration();
        let paused = self.is_paused();
        let next_ep = self.stream.next_episode();
        let mut quit_fs = false;
        let mut load_next: Option<(CatalogAnime, u32)> = None;

        Area::new(Id::unique("fs_hover_dock"))
            .order(Order::Foreground)
            .movable(false)
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -8.0))
            .show(ctx, |ui| {
                ui.set_width((screen.width() - 48.0).clamp(320.0, 920.0));
                Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(15, 18, 28, 224))
                    .stroke(Stroke::new(1.0, ACCENT_PRIMARY.gamma_multiply(0.45)))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui
                                .button(if paused { "▶" } else { "⏸" })
                                .clicked()
                            {
                                self.toggle_pause();
                            }

                            ui.label(
                                RichText::new(format!(
                                    "{} / {}",
                                    format_time(now),
                                    format_time(dur)
                                ))
                                .monospace()
                                .size(12.0)
                                .color(TEXT_MUTED),
                            );

                            let mut scrub = now;
                            ui.spacing_mut().slider_width = (ui.available_width() - 230.0).max(120.0);
                            if ui
                                .add(
                                    egui::Slider::new(&mut scrub, 0.0..=dur)
                                        .show_value(false)
                                        .trailing_fill(true),
                                )
                                .changed()
                            {
                                self.seek_to(scrub);
                            }

                            let mut vol = self.settings.volume;
                            ui.spacing_mut().slider_width = 65.0;
                            if ui
                                .add(
                                    egui::Slider::new(&mut vol, 0.0..=120.0)
                                        .text("🔊")
                                        .show_value(false),
                                )
                                .changed()
                            {
                                self.settings.volume = vol;
                                self.save_settings();
                                if let Some(mpv) = &self.mpv {
                                    mpv.set_volume(vol);
                                }
                            }

                            if let Some(np) = next_ep
                                && ui.button("⏭ Épisode suivant").clicked()
                            {
                                load_next = Some(np);
                            }

                            if ui.button("🗗 Quitter le plein écran").clicked() {
                                quit_fs = true;
                            }
                        });
                    });
            });

        if let Some(next) = load_next {
            self.pending_play = Some(next);
        }
        if quit_fs {
            self.set_fullscreen(ctx, false);
        }
    }

    fn render_transcript_sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("📜 Transcription (JP)").strong().size(15.0));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.checkbox(&mut self.filter_i_plus_one_only, "✨ i+1");
            });
        });

        if !self.jp_track.cues.is_empty() {
            let cov = self.compute_episode_coverage();
            let pct = cov.comprehension_pct();
            ui.add_space(4.0);
            Frame::NONE
                .fill(BG_ELEVATED)
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Compréhension : {pct:.0} %"))
                                .size(12.5)
                                .strong()
                                .color(if pct >= 85.0 {
                                    ACCENT_GREEN
                                } else {
                                    ACCENT_PRIMARY
                                }),
                        );
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "✨ {} i+1 • {} inconnus",
                                    cov.i_plus_one_cues, cov.unique_unknown
                                ))
                                .size(11.5)
                                .color(ACCENT_GOLD),
                            );
                        });
                    });
                });
        }

        ui.add_space(4.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.transcript_search)
                .hint_text("🔍 Chercher une réplique…")
                .desired_width(f32::INFINITY),
        );
        ui.separator();

        if self.jp_track.cues.is_empty() && self.current_video_path.is_some() {
            ui.label(
                RichText::new(
                    "Pas de sous-titres japonais pour l'instant.\n\nOuvre le menu « Sous-titres » : chercher en ligne, ou générer avec Whisper dans « Avancé ».",
                )
                .size(12.5)
                .color(TEXT_MUTED),
            );
            return;
        }

        let now = self.current_time();
        let active_idx = self.jp_track.active_index_at(now);
        let query = self.transcript_search.trim().to_lowercase();

        let cues_snapshot = self.jp_track.cues.clone();
        let mut rows = Vec::with_capacity(cues_snapshot.len());
        for cue in &cues_snapshot {
            if !contains_japanese(&cue.text) {
                continue;
            }
            let analyzed = self.analyze_line(&cue.text);
            if self.filter_i_plus_one_only && !analyzed.score.is_i_plus_one {
                continue;
            }
            if !query.is_empty() && !cue.text.to_lowercase().contains(&query) {
                continue;
            }
            rows.push((cue.clone(), analyzed.score.is_i_plus_one));
        }

        let mut clicked_cue: Option<usize> = None;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (cue, is_i1) in rows {
                    let is_active = active_idx == Some(cue.index);
                    let fill = if is_active {
                        ACCENT_PRIMARY.gamma_multiply(0.22)
                    } else {
                        BG_ELEVATED.gamma_multiply(0.55)
                    };
                    let stroke = if is_active {
                        Stroke::new(1.5, ACCENT_PRIMARY)
                    } else if is_i1 {
                        Stroke::new(1.0, ACCENT_GOLD.gamma_multiply(0.55))
                    } else {
                        Stroke::NONE
                    };

                    let resp = Frame::NONE
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(cue.format_timestamp())
                                        .monospace()
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                                if is_i1 {
                                    ui.label(
                                        RichText::new("✨ i+1")
                                            .size(11.0)
                                            .strong()
                                            .color(ACCENT_GOLD),
                                    );
                                }
                            });
                            ui.label(RichText::new(&cue.text).size(15.0).color(TEXT_MAIN));
                        })
                        .response
                        .interact(Sense::click());

                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if resp.clicked() {
                        clicked_cue = Some(cue.index);
                    }
                    ui.add_space(4.0);
                }
            });

        if let Some(idx) = clicked_cue {
            self.jump_to_cue(idx);
        }
    }

    fn render_video_and_subtitles(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let stage_rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(stage_rect, 0.0, Color32::BLACK);

        let mut do_toggle_fs = false;
        let mut do_toggle_pause = false;
        let mut vol_step = 0.0f64;

        if self.current_video_path.is_some()
            && let (Some(gl), Some(mpv)) = (frame.gl().cloned(), self.mpv.as_mut())
        {
            let ppp = ctx.pixels_per_point();
            let target_w = (stage_rect.width() * ppp).round() as u32;
            let target_h = (stage_rect.height() * ppp).round() as u32;
            mpv.render_frame_if_needed(&gl, target_w, target_h);

            if let Some(tex_id) = mpv.egui_tex_id {
                let resp = ui
                    .put(
                        stage_rect,
                        egui::Image::from_texture((tex_id, stage_rect.size())),
                    )
                    .interact(Sense::click());

                if resp.double_clicked() {
                    do_toggle_fs = true;
                } else if resp.clicked() {
                    do_toggle_pause = true;
                }

                // Molette souris sur la vidéo pour ajuster le volume (fonctionne aussi en plein écran !)
                if resp.hovered() && self.active_word.is_none() {
                    let wheel_y: f32 = ctx.input(|i| {
                        i.events
                            .iter()
                            .filter_map(|ev| {
                                if let egui::Event::MouseWheel { delta, .. } = ev {
                                    Some(delta.y)
                                } else {
                                    None
                                }
                            })
                            .sum()
                    });
                    if wheel_y.abs() > 0.01 {
                        vol_step = if wheel_y > 0.0 { 5.0 } else { -5.0 };
                    }
                }
            }
        } else {
            self.render_welcome_stage(ui, stage_rect);
        }

        if do_toggle_fs {
            self.toggle_fullscreen(&ctx);
        } else if do_toggle_pause {
            self.toggle_pause();
        }
        if vol_step != 0.0 {
            self.settings.volume = (self.settings.volume + vol_step).clamp(0.0, 120.0);
            if let Some(mpv) = &self.mpv {
                mpv.set_volume(self.settings.volume);
            }
            self.save_settings();
            self.show_toast(format!("🔊 Volume : {:.0} %", self.settings.volume));
        }

        if self.is_fullscreen(&ctx)
            && self.mouse_idle_sec >= 2.0
            && !self.is_paused()
            && self.active_word.is_none()
            && !self.fs_hover_dock
        {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }

        if self.current_video_path.is_some()
            && !self.is_fullscreen(&ctx)
            && let Some(hud) = self.stream.hud_text()
        {
            ui.painter().text(
                stage_rect.left_top() + Vec2::new(12.0, 10.0),
                Align2::LEFT_TOP,
                hud,
                FontId::proportional(12.5),
                Color32::from_white_alpha(150),
            );
        }

        // pre-roll: the first seconds are held back while the subtitles are found and aligned
        if self.preroll.is_some() {
            let mut skip = false;
            Area::new(Id::unique("preroll_card"))
                .order(Order::Foreground)
                .movable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(&ctx, |ui| {
                    Frame::NONE
                        .fill(Color32::from_black_alpha(190))
                        .stroke(Stroke::new(1.0, Color32::from_white_alpha(40)))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(26, 18))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.add_space(8.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Préparation des sous-titres…").size(17.0).strong().color(Color32::WHITE));
                                    ui.label(
                                        RichText::new("Recherche et alignement des sous-titres japonais avant la première réplique")
                                            .size(12.5)
                                            .color(Color32::from_gray(190)),
                                    );
                                });
                                ui.add_space(14.0);
                                if ui.button("Passer").clicked() {
                                    skip = true;
                                }
                            });
                        });
                });
            if skip {
                self.finish_preroll();
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }

        if self.current_video_path.is_some() && !self.settings.sub_lang.is_japanese() {
            let needs_jp = self.classic.source == ClassicSource::Machine
                && self.mkv_has_no_jp_subs
                && self.jp_track.cues.is_empty();
            if needs_jp {
                self.render_missing_jp_subs_banner(&ctx, stage_rect);
            } else {
                self.render_classic_overlay(ui, stage_rect);
            }
        } else if self.current_video_path.is_some()
            && self.mkv_has_no_jp_subs
            && self.jp_track.cues.is_empty()
        {
            self.render_missing_jp_subs_banner(&ctx, stage_rect);
        } else if self.official_overlay_active() {
            self.render_official_overlay(ui, stage_rect);
        } else {
            self.render_subtitle_overlay(ui, stage_rect);
        }
    }

    /// True while mpv paints the Japanese subtitle file itself and the words are made clickable from measured boxes.
    /// How mpv draws the subtitles (and the probe measures them).
    fn sub_look(&self) -> SubLook {
        if self.settings.original_sub_style {
            SubLook::original()
        } else {
            SubLook::natural((self.settings.subtitle_scale.clamp(0.7, 1.6) * 100.0).round() as u32)
        }
    }

    fn official_overlay_active(&self) -> bool {
        self.settings.official_subs
            && self.settings.sub_lang.is_japanese()
            && self.jp_track.is_external
            && self.official.mpv_file.is_some()
            && !self.official_fallback
    }

    fn render_missing_jp_subs_banner(&mut self, ctx: &egui::Context, stage_rect: Rect) {
        let pos = Pos2::new(stage_rect.center().x, stage_rect.max.y - 24.0);
        let mut trigger_whisper = false;
        let mut trigger_open = false;
        let mut trigger_online = false;
        let mut model_changed = false;

        Area::new(Id::unique("missing_jp_banner"))
            .order(Order::Foreground)
            .movable(false)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(14, 17, 28, 232))
                    .stroke(Stroke::new(1.0, ACCENT_GOLD.gamma_multiply(0.7)))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(18, 12))
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            if let Some((st, pct)) = &self.transcribe_status {
                                ui.label(
                                    RichText::new(format!("🎙 {st}"))
                                        .size(14.0)
                                        .strong()
                                        .color(ACCENT_GOLD),
                                );
                                ui.add_space(6.0);
                                ui.add(
                                    ProgressBar::new(*pct as f32 / 100.0)
                                        .desired_width(360.0)
                                        .show_percentage(),
                                );
                                ui.label(
                                    RichText::new(
                                        "Les sous-titres japonais apparaîtront dès que les premières répliques seront transcrites…",
                                    )
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                                );
                            } else {
                                ui.label(
                                    RichText::new(
                                        "Aucune piste de sous-titres japonais dans cette vidéo.",
                                    )
                                    .size(13.5)
                                    .color(TEXT_MAIN),
                                );
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    ComboBox::from_id_salt("whisper_model_sel")
                                        .selected_text(self.settings.whisper_model.label())
                                        .width(165.0)
                                        .show_ui(ui, |ui| {
                                            for choice in [
                                                crate::paths::WhisperModelChoice::Base,
                                                crate::paths::WhisperModelChoice::Small,
                                            ] {
                                                if ui
                                                    .selectable_label(
                                                        self.settings.whisper_model == choice,
                                                        choice.label(),
                                                    )
                                                    .clicked()
                                                {
                                                    self.settings.whisper_model = choice;
                                                    model_changed = true;
                                                }
                                            }
                                        });

                                    if ui
                                        .add(
                                            Button::new(
                                                RichText::new("🎙 Générer avec Whisper")
                                                    .strong()
                                                    .color(BG_DEEP),
                                            )
                                            .fill(ACCENT_GOLD),
                                        )
                                        .clicked()
                                    {
                                        trigger_whisper = true;
                                    }
                                    if ui.button("🔍 Chercher en ligne").clicked() {
                                        trigger_online = true;
                                    }
                                    if ui.button("🔄 Recherche automatique").clicked() {
                                        trigger_open = true;
                                    }
                                });
                            }
                        });
                    });
            });

        if model_changed {
            self.save_settings();
        }
        if trigger_whisper {
            self.start_whisper_jp_transcription(ctx);
        }
        if trigger_online {
            self.open_online_subs_modal(ctx);
        }
        if trigger_open {
            let key = self.settings.jimaku_api_key.clone();
            self.stream.retry_subtitles(ctx, &key);
            self.show_toast("Recherche des sous-titres japonais…");
        }
    }

    fn render_discover_view(&mut self, ui: &mut Ui) {
        let recent = self.settings.recent.clone();
        let history = self.settings.watch_history.clone();
        let progress = move |k: &str| history.get(k).map(|w| w.progress_fraction());
        let now_playing = self.current_video_path.is_some();
        let out = self.stream.render_discover(ui, &recent, &progress, now_playing);
        if let Some((anime, ep)) = out.play {
            self.pending_play = Some((anime, ep));
        }
        if out.goto_player {
            self.view = AppView::Player;
        }
        if self.stream.is_loading() {
            let c = ui.clip_rect().center();
            self.stream.render_loading_card(ui, Pos2::new(c.x, c.y + 40.0));
        }
    }

    fn render_welcome_stage(&mut self, ui: &mut Ui, stage_rect: Rect) {
        if self.stream.is_loading() {
            ui.painter().rect_filled(stage_rect, 0.0, BG_DEEP);
            self.stream.render_loading_card(ui, stage_rect.center());
            return;
        }
        ui.painter().rect_filled(stage_rect, 0.0, BG_DEEP);
        let card_w = 600.0f32.min(stage_rect.width() - 32.0);
        let card_rect = Rect::from_center_size(
            Pos2::new(stage_rect.center().x, stage_rect.center().y - 55.0),
            Vec2::new(card_w, 235.0),
        );

        ui.scope_builder(egui::UiBuilder::new().max_rect(card_rect), |ui| {
            Frame::NONE
                .fill(BG_PANEL.gamma_multiply(0.92))
                .stroke(Stroke::new(1.0, ACCENT_PRIMARY.gamma_multiply(0.35)))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(22))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("見る仮名 Mirukana — immersion japonaise")
                                .size(20.0)
                                .strong()
                                .color(TEXT_MAIN),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Regarde un anime en streaming — les sous-titres japonais sont trouvés automatiquement.\nSurvole un mot pour sa définition (JMdict) et son accent, et crée une carte Anki en un clic.",
                            )
                            .size(13.5)
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(14.0);

                        ui.horizontal(|ui| {
                            if self.mpv.is_some() {
                                ui.label(
                                    RichText::new("✓ Lecteur prêt")
                                        .color(ACCENT_GREEN)
                                        .strong(),
                                );
                                if ui.button("🔭 Parcourir le catalogue").clicked() {
                                    self.view = AppView::Discover;
                                }
                            } else {
                                ui.label(
                                    RichText::new("⚠ libmpv-2.dll introuvable")
                                        .color(ACCENT_GOLD)
                                        .strong(),
                                );
                                let installing = self.dll_install_rx.is_some();
                                if ui
                                    .add_enabled(
                                        !installing,
                                        Button::new(if installing {
                                            "⏳ Téléchargement…"
                                        } else {
                                            "⬇ Installer libmpv-2.dll (1 clic)"
                                        }),
                                    )
                                    .clicked()
                                {
                                    self.trigger_libmpv_download();
                                }
                            }
                        });

                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(
                                "[F11 / double-clic] Plein écran • [Z] Remplir l'écran • [Molette] Volume • [Espace] Lecture/Pause • [A / S / D] Répliques",
                            )
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );
                    });
                });
        });
    }

    fn render_subtitle_overlay(&mut self, ui: &mut Ui, stage_rect: Rect) {
        let now = self.current_time();

        let primary_text: String = if self.jp_track.is_external || self.current_video_path.is_none()
        {
            match self.jp_track.active_cue_at(now) {
                Some(c) if contains_japanese(&c.text) => c.text.clone(),
                _ => return,
            }
        } else if !self.live_embedded_primary.is_empty() {
            self.live_embedded_primary.clone()
        } else if let Some(c) = self.jp_track.active_cue_at(now)
            && contains_japanese(&c.text)
        {
            c.text.clone()
        } else {
            return;
        };

        let analyzed = self.analyze_line(&primary_text);
        if analyzed.tokens.is_empty() {
            return;
        }

        // Sentence translation: current line now, next line in advance.
        let mut trans_view: Option<TransState> = None;
        if self.settings.show_translation {
            let ctx = ui.ctx().clone();
            trans_view = self.translation_view(&ctx, &primary_text);
        }
        let mut hovered_translation = false;
        let mut retry_translation = false;

        let is_fs = self.is_fullscreen(ui.ctx());
        let bottom_margin = if is_fs { 44.0 } else { 28.0 };
        let base_scale = self.settings.subtitle_scale.clamp(0.7, 1.6);
        let font_scale = if is_fs { base_scale * 1.28 } else { base_scale };

        let max_w = (stage_rect.width() - 80.0).clamp(260.0, 1180.0);
        let bottom_anchor = Pos2::new(stage_rect.center().x, stage_rect.max.y - bottom_margin);

        let mut hovered_any_word = false;
        let mut newly_selected: Option<SelectedWordPopup> = None;

        Area::new(Id::unique("jiten_sub_overlay"))
            .order(Order::Foreground)
            .movable(false)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(bottom_anchor)
            .show(ui.ctx(), |ui| {
                let rows = layout_classic_subtitle_rows(
                    ui.painter(),
                    &analyzed.tokens,
                    self.settings.show_furigana,
                    font_scale,
                    max_w,
                );

                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0 * font_scale;

                    for row in &rows {
                        let (row_rect, _) = ui.allocate_exact_size(
                            Vec2::new(row.total_width, row.ruby_height + row.main_height),
                            Sense::hover(),
                        );

                        let mut cursor_x = row_rect.min.x;
                        let main_y = row_rect.min.y + row.ruby_height;

                        for item in &row.items {
                            let tok = &analyzed.tokens[item.tok_idx];
                            let tok_rect = Rect::from_min_size(
                                Pos2::new(cursor_x, row_rect.min.y),
                                Vec2::new(item.width, row.ruby_height + row.main_height),
                            );

                            let sense = if tok.is_clickable() {
                                Sense::click()
                            } else {
                                Sense::hover()
                            };
                            let resp = ui.interact(
                                tok_rect,
                                ui.scope_id().with(("sub_tok", item.tok_idx)),
                                sense,
                            );

                            let is_hovered = tok.is_clickable() && resp.hovered();
                            let fg_color = if is_hovered {
                                Color32::from_rgb(138, 196, 255)
                            } else {
                                Color32::WHITE
                            };

                            let mut span_x = cursor_x;
                            for sg in &item.spans {
                                let main_w = sg.main_galley.size().x;
                                let text_x = span_x + (sg.width - main_w) * 0.5;

                                if let Some(rg) = &sg.ruby_galley {
                                    let rw = rg.size().x;
                                    let rh = rg.size().y;
                                    let rx = span_x + (sg.width - rw) * 0.5;
                                    let ry = (main_y - rh + 2.0 * font_scale).max(row_rect.min.y);
                                    paint_outlined_galley(
                                        ui.painter(),
                                        Pos2::new(rx, ry),
                                        Arc::clone(rg),
                                        fg_color,
                                        1.35 * font_scale,
                                    );
                                }

                                paint_outlined_galley(
                                    ui.painter(),
                                    Pos2::new(text_x, main_y),
                                    Arc::clone(&sg.main_galley),
                                    fg_color,
                                    2.0 * font_scale,
                                );

                                span_x += sg.width;
                            }

                            if is_hovered {
                                let uy = row_rect.max.y + 1.0;
                                ui.painter().line_segment(
                                    [
                                        Pos2::new(tok_rect.min.x + 1.0, uy),
                                        Pos2::new(tok_rect.max.x - 1.0, uy),
                                    ],
                                    Stroke::new(2.2, ACCENT_PRIMARY),
                                );
                            }

                            if tok.is_clickable() && (is_hovered || resp.clicked()) {
                                hovered_any_word = true;
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);

                                let already_pinned = self
                                    .active_word
                                    .as_ref()
                                    .is_some_and(|w| w.pinned && !resp.clicked());

                                if !already_pinned {
                                    newly_selected = Some(self.make_word_popup(
                                        &analyzed.tokens,
                                        item.tok_idx,
                                        Pos2::new(tok_rect.center().x, tok_rect.min.y - 10.0),
                                        resp.clicked(),
                                        &primary_text,
                                    ));
                                }
                            }

                            cursor_x += item.width;
                        }
                    }

                    if let Some(view) = &trans_view {
                        ui.add_space(6.0 * font_scale);
                        let (hov, retry) = translation_strip(ui, view, max_w, font_scale, self.settings.translation_hover_only && !hovered_any_word);
                        hovered_translation = hov;
                        retry_translation = retry;
                    }
                });
            });

        if retry_translation {
            let key = self.translation_key(&primary_text);
            self.translations.remove(&key);
        }

        if let Some(sel) = newly_selected {
            self.active_word = Some(sel);
        }

        if hovered_translation {
            ui.ctx().request_repaint();
        }
        let hovered_any_word = hovered_any_word || hovered_translation;
        if self.settings.pause_on_word_hover {
            if hovered_any_word && !self.is_paused() {
                self.set_paused(true);
                self.auto_paused_by_hover = true;
            } else if !hovered_any_word
                && self.auto_paused_by_hover
                && self.active_word.as_ref().is_none_or(|w| !w.pinned)
            {
                self.set_paused(false);
                self.auto_paused_by_hover = false;
                self.active_word = None;
            }
        } else if !hovered_any_word && self.active_word.as_ref().is_some_and(|w| !w.pinned) {
            self.active_word = None;
        }
    }

    /// Everything the word card shows for the token `idx` of a line: dictionary entries, kanji, pitch accent.
    fn make_word_popup(&self, tokens: &[JpToken], idx: usize, anchor_pos: Pos2, pinned: bool, sentence: &str) -> SelectedWordPopup {
        let tok = &tokens[idx];
        let entries = self.db.lookup_at_token_lang(tokens, idx, self.settings.dict_language).unwrap_or_default();
        let target_lemma = entries.first().map(|e| e.expression.clone()).unwrap_or_else(|| tok.base_form.clone());
        let target_reading = entries.first().map(|e| e.reading.clone()).unwrap_or_else(|| tok.reading_hira.clone());
        let kanji_source = format!("{}{}", target_lemma, tok.surface);
        let kanji_list = self.db.lookup_kanji_in_word(&kanji_source).unwrap_or_default();
        let mut pitch_accents = self.db.lookup_pitch(&target_lemma, &target_reading);
        if pitch_accents.is_empty() && target_lemma != tok.base_form {
            pitch_accents = self.db.lookup_pitch(&tok.base_form, &tok.reading_hira);
        }
        let prev_tab = self.active_word.as_ref().map(|w| w.tab).unwrap_or(PopupTab::Dictionary);
        SelectedWordPopup {
            token: tok.clone(),
            target_lemma,
            target_reading,
            entries,
            kanji_list,
            pitch_accents,
            sentence_jp: sentence.to_string(),
            anchor_pos,
            pinned,
            tab: prev_tab,
        }
    }

    /// Pause on hover and release again, as for the drawn subtitles.
    fn apply_hover_pause(&mut self, hovered_any_word: bool) {
        if self.settings.pause_on_word_hover {
            if hovered_any_word && !self.is_paused() {
                self.set_paused(true);
                self.auto_paused_by_hover = true;
            } else if !hovered_any_word
                && self.auto_paused_by_hover
                && self.active_word.as_ref().is_none_or(|w| !w.pinned)
            {
                self.set_paused(false);
                self.auto_paused_by_hover = false;
                self.active_word = None;
            }
        } else if !hovered_any_word && self.active_word.as_ref().is_some_and(|w| !w.pinned) {
            self.active_word = None;
        }
    }

    /// Official subtitles: mpv has painted the line; invisible boxes (measured by the hidden probe) make its words clickable.
    fn render_official_overlay(&mut self, ui: &mut Ui, stage_rect: Rect) {
        let now = self.current_time();
        let Some(idx) = self.jp_track.active_index_at(now) else {
            self.apply_hover_pause(false);
            return;
        };
        let text = match self.jp_track.cues.get(idx) {
            Some(c) if contains_japanese(&c.text) => c.text.clone(),
            _ => {
                self.apply_hover_pause(false);
                return;
            }
        };
        // not measured yet (the first lines of a freshly loaded file): the line is on screen but not clickable for a moment
        let Some(Some(ink)) = self.official.ink(idx).cloned() else {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
            self.apply_hover_pause(false);
            return;
        };
        let analyzed = self.analyze_line(&text);
        let aspect = self.mpv.as_ref().map(|m| m.video_aspect()).unwrap_or(16.0 / 9.0);
        let video = official::video_rect(stage_rect, aspect);
        let rects = official::token_rects(&text, &analyzed.tokens, &ink, video);

        let mut hovered_any_word = false;
        let mut newly_selected: Option<SelectedWordPopup> = None;
        let painter = ui.ctx().layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("official_hits")));
        for (ti, rect) in &rects {
            let hit = rect.expand2(Vec2::new(1.0, 3.0));
            let resp = ui.interact(hit, ui.scope_id().with(("official_tok", idx, *ti)), Sense::click());
            let hovered = resp.hovered();
            if hovered {
                painter.rect_filled(hit, CornerRadius::same(4), Color32::from_rgba_unmultiplied(138, 196, 255, 60));
                painter.line_segment(
                    [Pos2::new(hit.min.x + 1.0, hit.max.y), Pos2::new(hit.max.x - 1.0, hit.max.y)],
                    Stroke::new(2.2, ACCENT_PRIMARY),
                );
            }
            if hovered || resp.clicked() {
                hovered_any_word = true;
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                let already_pinned = self.active_word.as_ref().is_some_and(|w| w.pinned && !resp.clicked());
                if !already_pinned {
                    newly_selected = Some(self.make_word_popup(
                        &analyzed.tokens,
                        *ti,
                        Pos2::new(hit.center().x, hit.min.y - 10.0),
                        resp.clicked(),
                        &text,
                    ));
                }
            }
        }

        // Translation line: at the very bottom of the picture, the subtitle just above it (see `translation_line`)
        let mut hovered_translation = false;
        if self.settings.show_translation {
            let ctx = ui.ctx().clone();
            if let Some(view) = self.translation_view(&ctx, &text) {
                let bnd = ink.bounds();
                let sub_rect = Rect::from_min_max(
                    Pos2::new(video.min.x + bnd.x0 * video.width(), video.min.y + bnd.y0 * video.height()),
                    Pos2::new(video.min.x + bnd.x1 * video.width(), video.min.y + bnd.y1 * video.height()),
                );
                let (hov, retry) = translation_line(ui, &view, video, sub_rect, self.settings.translation_hover_only);
                hovered_translation = hov;
                if retry {
                    let key = self.translation_key(&text);
                    self.translations.remove(&key);
                }
            }
        }

        if let Some(sel) = newly_selected {
            self.active_word = Some(sel);
        }
        if hovered_translation {
            ui.ctx().request_repaint();
        }
        self.apply_hover_pause(hovered_any_word || hovered_translation);
    }

    fn render_jiten_popup(&mut self, ctx: &egui::Context) {
        let Some(mut sel) = self.active_word.clone() else {
            return;
        };

        let mut close_popup = false;
        let mut status_change: Option<WordStatus> = None;
        let mut trigger_mine = false;
        let mut popup_lang_changed = false;
        let mut dict_lang = self.settings.dict_language;

        let screen = ctx.content_rect();
        let popup_w = 505.0f32.min(screen.width() - 24.0);
        let clamped_x = sel
            .anchor_pos
            .x
            .clamp(screen.min.x + popup_w * 0.5 + 12.0, screen.max.x - popup_w * 0.5 - 12.0);
        let anchor = Pos2::new(clamped_x, sel.anchor_pos.y.max(screen.min.y + 340.0));

        Area::new(Id::unique("mirukana_jiten_popup"))
            .order(Order::Tooltip)
            .movable(false)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(anchor)
            .show(ctx, |ui| {
                ui.set_width(popup_w);
                Frame::NONE
                    .fill(BG_ELEVATED)
                    .stroke(Stroke::new(1.5, ACCENT_PRIMARY))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&sel.target_lemma)
                                    .size(24.0)
                                    .strong()
                                    .color(TEXT_MAIN),
                            );
                            if sel.target_reading != sel.target_lemma {
                                ui.label(
                                    RichText::new(format!("【{}】", sel.target_reading))
                                        .size(15.0)
                                        .color(ACCENT_PRIMARY),
                                );
                            }

                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("✕").clicked() {
                                    close_popup = true;
                                }
                                // right-to-left layout: iterate backwards so the buttons read EN FR ES DE RU
                                for lang in DictLanguage::ALL.iter().rev().copied() {
                                    if ui
                                        .selectable_label(dict_lang == lang, RichText::new(lang.short_label()).size(12.5))
                                        .on_hover_text(lang.label())
                                        .clicked()
                                        && dict_lang != lang
                                    {
                                        dict_lang = lang;
                                        popup_lang_changed = true;
                                    }
                                }
                                if !sel.kanji_list.is_empty() {
                                    if ui
                                        .selectable_label(
                                            sel.tab == PopupTab::Kanji,
                                            format!("漢 Kanji ({})", sel.kanji_list.len()),
                                        )
                                        .clicked()
                                    {
                                        sel.tab = PopupTab::Kanji;
                                    }
                                    if ui
                                        .selectable_label(
                                            sel.tab == PopupTab::Dictionary,
                                            format!("📖 Mots ({})", sel.entries.len()),
                                        )
                                        .clicked()
                                    {
                                        sel.tab = PopupTab::Dictionary;
                                    }
                                }
                            });
                        });

                        if sel.token.surface != sel.target_lemma {
                            let prefix = if matches!(
                                sel.token.pos,
                                PartOfSpeech::Verb | PartOfSpeech::Adjective
                            ) {
                                "Forme conjuguée"
                            } else {
                                "Dans la phrase"
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{prefix}: {}  •  {}",
                                    sel.token.surface,
                                    sel.token.pos.label_fr()
                                ))
                                .size(12.0)
                                .color(TEXT_MUTED),
                            );
                        }

                        // Diagramme Pitch Accent (Kanjium)
                        if !sel.pitch_accents.is_empty() {
                            ui.add_space(4.0);
                            render_pitch_accent_diagram(
                                ui,
                                &sel.target_reading,
                                &sel.pitch_accents,
                            );
                        }

                        ui.separator();

                        ScrollArea::vertical()
                            .id_salt("jiten_popup_scroll")
                            .max_height(240.0)
                            .show(ui, |ui| match sel.tab {
                                PopupTab::Dictionary => {
                                    if sel.entries.is_empty() {
                                        ui.label(
                                            RichText::new(
                                                "Aucune entrée JMdict exacte pour cette forme.",
                                            )
                                            .size(13.0)
                                            .color(TEXT_MUTED),
                                        );
                                    } else {
                                        for (e_idx, entry) in sel.entries.iter().take(5).enumerate()
                                        {
                                            if e_idx > 0 {
                                                ui.separator();
                                            }
                                            ui.horizontal_wrapped(|ui| {
                                                if e_idx > 0 {
                                                    ui.label(
                                                        RichText::new(&entry.expression)
                                                            .size(16.5)
                                                            .strong()
                                                            .color(TEXT_MAIN),
                                                    );
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "【{}】",
                                                            entry.reading
                                                        ))
                                                        .size(13.0)
                                                        .color(ACCENT_PRIMARY),
                                                    );
                                                }
                                                if entry.is_common {
                                                    ui.label(
                                                        RichText::new("★ Courant")
                                                            .size(11.5)
                                                            .strong()
                                                            .color(ACCENT_GREEN),
                                                    );
                                                }
                                                if !entry.pos_summary.is_empty() {
                                                    ui.label(
                                                        RichText::new(&entry.pos_summary)
                                                            .size(11.5)
                                                            .color(ACCENT_SAKURA),
                                                    );
                                                }
                                                let (senses, is_en_fallback) =
                                                    entry.senses_for(dict_lang);
                                                if is_en_fallback && !senses.is_empty() {
                                                    ui.label(
                                                        RichText::new("[EN]")
                                                            .size(10.5)
                                                            .color(TEXT_MUTED),
                                                    );
                                                }
                                            });

                                            let (senses, is_en_fallback) =
                                                entry.senses_for(dict_lang);
                                            for (s_idx, sense) in senses.iter().take(5).enumerate() {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{}. {}",
                                                        s_idx + 1,
                                                        sense.glosses.join(", ")
                                                    ))
                                                    .size(14.0)
                                                    .color(TEXT_MAIN),
                                                );
                                            }
                                            if !is_en_fallback
                                                && dict_lang != DictLanguage::English
                                                && let Some(en_first) = entry.senses_en.first()
                                            {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "   [EN] {}",
                                                        en_first.glosses.join(", ")
                                                    ))
                                                    .size(12.0)
                                                    .color(TEXT_MUTED),
                                                );
                                            }
                                            ui.add_space(3.0);
                                        }
                                    }
                                }
                                PopupTab::Kanji => {
                                    for (k_idx, k) in sel.kanji_list.iter().enumerate() {
                                        if k_idx > 0 {
                                            ui.add_space(6.0);
                                        }
                                        Frame::NONE
                                            .fill(BG_PANEL)
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(Margin::same(10))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(&k.literal)
                                                            .size(32.0)
                                                            .strong()
                                                            .color(ACCENT_GOLD),
                                                    );
                                                    ui.add_space(8.0);
                                                    ui.vertical(|ui| {
                                                        ui.horizontal_wrapped(|ui| {
                                                            if let Some(jlpt) = k.jlpt {
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "JLPT N{jlpt}"
                                                                    ))
                                                                    .size(11.5)
                                                                    .strong()
                                                                    .color(ACCENT_GREEN),
                                                                );
                                                            }
                                                            if let Some(st) = k.strokes {
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "{st} traits"
                                                                    ))
                                                                    .size(11.5)
                                                                    .color(TEXT_MUTED),
                                                                );
                                                            }
                                                            if let Some(freq) = k.frequency {
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "Fréq. n°{freq}"
                                                                    ))
                                                                    .size(11.5)
                                                                    .color(ACCENT_PRIMARY),
                                                                );
                                                            }
                                                        });

                                                        let (meanings_slice, is_k_fb) =
                                                            k.meanings_for(dict_lang);
                                                        if !meanings_slice.is_empty() {
                                                            let prefix = if is_k_fb {
                                                                "[EN] "
                                                            } else {
                                                                ""
                                                            };
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "{prefix}{}",
                                                                    meanings_slice.join(", ")
                                                                ))
                                                                .size(13.5)
                                                                .color(TEXT_MAIN),
                                                            );
                                                        }
                                                        if !k.on_readings.is_empty() {
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "音 On: {}",
                                                                    k.on_readings.join(" ・ ")
                                                                ))
                                                                .size(12.0)
                                                                .color(ACCENT_SAKURA),
                                                            );
                                                        }
                                                        if !k.kun_readings.is_empty() {
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "訓 Kun: {}",
                                                                    k.kun_readings.join(" ・ ")
                                                                ))
                                                                .size(12.0)
                                                                .color(ACCENT_PRIMARY),
                                                            );
                                                        }
                                                    });
                                                });
                                            });
                                    }
                                }
                            });

                        ui.separator();

                        let cur_status = self.db.word_status(&sel.target_lemma);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for (st, label) in [
                                (WordStatus::Unknown, "Nouveau"),
                                (WordStatus::Learning, "En cours"),
                                (WordStatus::Known, "✓ Connu"),
                                (WordStatus::Mastered, "★ Maîtrisé"),
                                (WordStatus::Ignored, "Ignoré"),
                            ] {
                                if ui.selectable_label(cur_status == st, label).clicked() {
                                    status_change = Some(st);
                                }
                            }

                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new("📸 + Anki").strong().color(BG_DEEP),
                                        )
                                        .fill(ACCENT_PRIMARY),
                                    )
                                    .on_hover_text(
                                        "Crée une carte Anki avec la capture de la scène, l'extrait audio et la phrase surlignée",
                                    )
                                    .clicked()
                                {
                                    trigger_mine = true;
                                }
                            });
                        });
                    });
            });

        if popup_lang_changed {
            self.settings.dict_language = dict_lang;
            self.trans_track = TransTrack::default();
            self.save_settings();
            sel.entries.sort_by(|a, b| {
                let (sa, fa) = a.senses_for(dict_lang);
                let (sb, fb) = b.senses_for(dict_lang);
                let has_a = !sa.is_empty() && !fa;
                let has_b = !sb.is_empty() && !fb;
                has_b
                    .cmp(&has_a)
                    .then_with(|| b.is_common.cmp(&a.is_common))
            });
        }

        self.active_word = Some(sel.clone());

        if let Some(st) = status_change {
            let _ = self.db.set_word_status(&sel.target_lemma, st);
            self.invalidate_scores();
            self.show_toast(format!("{} → {}", sel.target_lemma, st.label_fr()));
        }

        if trigger_mine {
            let entry_opt = sel.entries.first();
            let meaning_html = if let Some(e) = entry_opt {
                let (senses, _) = e.senses_for(self.settings.dict_language);
                senses
                    .iter()
                    .take(4)
                    .enumerate()
                    .map(|(i, s)| format!("{}. {}", i + 1, s.glosses.join(", ")))
                    .collect::<Vec<_>>()
                    .join("<br>")
            } else {
                sel.token.pos.label_en().to_string()
            };

            let pos_str = entry_opt
                .filter(|e| !e.pos_summary.is_empty())
                .map(|e| e.pos_summary.clone())
                .unwrap_or_else(|| sel.token.pos.label_en().to_string());

            let pitch_summary = sel
                .pitch_accents
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(", ");

            let kanji_summary = sel
                .kanji_list
                .iter()
                .map(|k| {
                    let (meanings, _) = k.meanings_for(self.settings.dict_language);
                    let m = meanings.first().cloned().unwrap_or_default();
                    if m.is_empty() {
                        k.literal.clone()
                    } else {
                        format!("{} ({})", k.literal, m)
                    }
                })
                .collect::<Vec<_>>()
                .join("  •  ");

            let ep_name = (!self.current_title.is_empty()).then(|| self.current_title.clone());

            let now = self.current_time();
            let source_label = match &ep_name {
                Some(ep) => format!("{ep} • {}", format_time(now)),
                None => format!("Mirukana • {}", format_time(now)),
            };

            // Capture d'écran de la scène
            let screenshot_jpg = if self.anki_cfg.include_screenshot && self.current_video_path.is_some()
            {
                self.mpv
                    .as_ref()
                    .and_then(|m| m.capture_video_screenshot_jpg().ok())
            } else {
                None
            };

            // Extrait audio exact de la réplique
            let audio_wav = if self.anki_cfg.include_audio
                && let Some(video_path) = &self.current_video_path
                && let Some(mpv) = &self.mpv
            {
                let (clip_s, clip_e) = if let Some(cue) = self.jp_track.active_cue_at(now) {
                    (
                        (cue.start_sec + self.jp_track.offset_sec).max(0.0),
                        (cue.end_sec + self.jp_track.offset_sec).max(0.5),
                    )
                } else {
                    ((now - 1.5).max(0.0), now + 1.5)
                };
                mpv.extract_anki_audio_clip_wav(video_path, clip_s, clip_e, self.selected_audio_id)
                    .ok()
            } else {
                None
            };

            let has_shot = screenshot_jpg.is_some();
            let has_audio = audio_wav.is_some();

            let surface_to_hl = sel
                .entries
                .first()
                .filter(|e| !e.matched_term.is_empty() && sel.sentence_jp.contains(&e.matched_term))
                .map(|e| e.matched_term.clone())
                .unwrap_or_else(|| sel.token.surface.clone());

            let client = AnkiClient::new(&self.anki_cfg.addr);
            let card = MinedCard {
                word: sel.target_lemma.clone(),
                surface_in_sentence: surface_to_hl,
                reading: sel.target_reading.clone(),
                pos: pos_str,
                pitch_summary,
                meaning_html,
                sentence_jp: sel.sentence_jp.clone(),
                kanji_summary,
                source_label,
                episode_tag: ep_name,
                screenshot_jpg,
                audio_wav,
            };

            match client.add_card(&self.anki_cfg, &card) {
                Ok(_) => {
                    let _ = self
                        .db
                        .set_word_status(&sel.target_lemma, WordStatus::Learning);
                    self.invalidate_scores();
                    let details = match (has_shot, has_audio) {
                        (true, true) => "image + audio + phrase",
                        (true, false) => "image + phrase",
                        (false, true) => "audio + phrase",
                        (false, false) => "phrase du contexte",
                    };
                    self.show_toast(format!(
                        "📸 Carte Anki « {} » créée ({details}) !",
                        card.word
                    ));
                }
                Err(e) => self.show_toast(format!("{e}")),
            }
        }

        if close_popup {
            self.active_word = None;
        }
    }

    fn render_online_subs_window(&mut self, ctx: &egui::Context) {
        if !self.show_online_subs_modal {
            return;
        }
        let mut open = self.show_online_subs_modal;
        let mut open_dir: Option<(String, String)> = None;
        let mut download_file: Option<RemoteSubFile> = None;
        let mut run_jimaku = false;

        Window::new("🔍 Sous-titres japonais en ligne (Kitsunekko / Jimaku)")
            .open(&mut open)
            .resizable(true)
            .default_width(580.0)
            .default_height(460.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Anime :");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.online_query)
                            .hint_text("ex. Serial Experiments Lain, Frieren…")
                            .desired_width(260.0),
                    );
                    if !self.settings.jimaku_api_key.trim().is_empty()
                        && ui.button("🔎 Chercher sur Jimaku").clicked()
                    {
                        run_jimaku = true;
                    }
                });

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Clé API Jimaku (facultative) :").size(11.5).color(TEXT_MUTED));
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut self.settings.jimaku_api_key)
                                .password(true)
                                .desired_width(200.0),
                        )
                        .changed()
                    {
                        self.save_settings();
                    }
                });

                if let Some(busy) = &self.online_busy {
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("⏳ {busy}")).color(ACCENT_GOLD));
                }

                ui.separator();

                ui.columns(2, |cols| {
                    cols[0].label(
                        RichText::new(format!("Séries Kitsunekko ({})", self.online_catalog.len()))
                            .strong()
                            .color(ACCENT_PRIMARY),
                    );
                    let q = self.online_query.trim().to_lowercase();
                    ScrollArea::vertical()
                        .id_salt("kitsunekko_dirs_scroll")
                        .max_height(320.0)
                        .show(&mut cols[0], |ui| {
                            let mut shown = 0usize;
                            for d in &self.online_catalog {
                                if !q.is_empty() && !d.title.to_lowercase().contains(&q) {
                                    continue;
                                }
                                let active = self.online_selected_dir_title == d.title;
                                if ui.selectable_label(active, &d.title).clicked() {
                                    open_dir = Some((d.title.clone(), d.dir_param.clone()));
                                }
                                shown += 1;
                                if shown >= 150 {
                                    break;
                                }
                            }
                        });

                    cols[1].label(
                        RichText::new(if self.online_selected_dir_title.is_empty() {
                            "Fichiers disponibles".to_string()
                        } else {
                            format!("Fichiers : {}", self.online_selected_dir_title)
                        })
                        .strong()
                        .color(ACCENT_GREEN),
                    );
                    ScrollArea::vertical()
                        .id_salt("kitsunekko_files_scroll")
                        .max_height(320.0)
                        .show(&mut cols[1], |ui| {
                            if self.online_files.is_empty() {
                                ui.label(
                                    RichText::new("Choisis un anime à gauche.")
                                        .size(12.5)
                                        .color(TEXT_MUTED),
                                );
                            } else {
                                for f in &self.online_files {
                                    if ui
                                        .button(format!("⬇ {}", f.name))
                                        .on_hover_text("Télécharger et charger dans Mirukana")
                                        .clicked()
                                    {
                                        download_file = Some(f.clone());
                                    }
                                }
                            }
                        });
                });
            });

        self.show_online_subs_modal = open;

        if let Some((title, dir_param)) = open_dir {
            let (tx, rx) = mpsc::channel();
            self.online_rx = Some(rx);
            self.online_busy = Some(format!("Chargement de {title}…"));
            let egui_ctx = ctx.clone();
            thread::spawn(move || {
                let res = fetch_kitsunekko_files(&dir_param).map_err(|e| e.to_string());
                let _ = tx.send(OnlineSubEvent::Files { title, res });
                egui_ctx.request_repaint();
            });
        } else if run_jimaku {
            let (tx, rx) = mpsc::channel();
            self.online_rx = Some(rx);
            self.online_busy = Some("Recherche sur Jimaku…".to_string());
            let key = self.settings.jimaku_api_key.clone();
            let q = self.online_query.clone();
            let egui_ctx = ctx.clone();
            thread::spawn(move || {
                let res = search_jimaku(&key, &q).map_err(|e| e.to_string());
                let _ = tx.send(OnlineSubEvent::Files {
                    title: format!("Jimaku: {q}"),
                    res,
                });
                egui_ctx.request_repaint();
            });
        } else if let Some(rf) = download_file {
            let dest_dir = self.paths.sub_cache_dir().join("manual");
            let (tx, rx) = mpsc::channel();
            self.online_rx = Some(rx);
            self.online_busy = Some(format!("Téléchargement de {}…", rf.name));
            let egui_ctx = ctx.clone();
            thread::spawn(move || {
                let res = download_and_extract_subs(&rf.download_url, &rf.name, &dest_dir)
                    .map_err(|e| e.to_string());
                let _ = tx.send(OnlineSubEvent::Downloaded(res));
                egui_ctx.request_repaint();
            });
        }
    }

    fn render_tracks_window(&mut self, ctx: &egui::Context) {
        if !self.show_tracks_modal {
            return;
        }
        let mut open = self.show_tracks_modal;

        let audio_tracks: Vec<_> = self
            .tracks
            .iter()
            .filter(|t| t.track_type == "audio")
            .cloned()
            .collect();
        let jp_sub_tracks: Vec<_> = self
            .tracks
            .iter()
            .filter(|t| t.track_type == "sub" && t.is_japanese_lang())
            .cloned()
            .collect();
        let other_sub_count = self
            .tracks
            .iter()
            .filter(|t| t.track_type == "sub" && !t.is_japanese_lang())
            .count();

        let mut pick_audio: Option<i64> = None;
        let mut pick_sub: Option<Option<i64>> = None;

        Window::new("🌐 Pistes audio et sous-titres japonais")
            .open(&mut open)
            .resizable(false)
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("🔊 Pistes audio")
                        .strong()
                        .size(15.0)
                        .color(ACCENT_PRIMARY),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for a in &audio_tracks {
                        let active = self.selected_audio_id == Some(a.id);
                        if ui
                            .selectable_label(
                                active,
                                format!("{} ({})", a.display_label(), a.codec),
                            )
                            .clicked()
                        {
                            pick_audio = Some(a.id);
                        }
                    }
                });

                ui.add_space(10.0);
                ui.separator();
                ui.label(
                    RichText::new("💬 Sous-titres japonais intégrés")
                        .strong()
                        .size(15.0)
                        .color(ACCENT_PRIMARY),
                );
                ui.add_space(4.0);

                if jp_sub_tracks.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "Aucune piste de sous-titres japonais dans ce fichier ({other_sub_count} piste(s) dans d'autres langues ignorée(s)).\nUtilise le menu « Sous-titres » pour chercher en ligne ou générer avec Whisper."
                        ))
                        .size(13.0)
                        .color(TEXT_MUTED),
                    );
                } else {
                    for s in &jp_sub_tracks {
                        let active =
                            !self.jp_track.is_external && self.selected_emb_jp_id == Some(s.id);
                        if ui
                            .selectable_label(
                                active,
                                format!("{} ({})", s.display_label(), s.codec),
                            )
                            .clicked()
                        {
                            pick_sub = Some(Some(s.id));
                        }
                    }
                    if ui.small_button("Désactiver").clicked() {
                        pick_sub = Some(None);
                    }
                }
            });

        self.show_tracks_modal = open;

        if let Some(aid) = pick_audio {
            self.selected_audio_id = Some(aid);
            if let Some(mpv) = &self.mpv {
                mpv.set_audio_track(aid);
            }
        }
        if let Some(sid) = pick_sub {
            self.jp_track.is_external = false;
            self.current_sub_path = None;
            self.jp_track.cues.clear();
            self.live_embedded_primary.clear();
            self.selected_emb_jp_id = sid;
            if let Some(mpv) = &self.mpv {
                mpv.set_primary_sub_track(sid);
            }
        }
    }

    fn render_anki_settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_anki_modal {
            return;
        }
        let mut open = self.show_anki_modal;
        let mut sync_anki_lists = false;
        let mut trigger_vocab_import = false;
        let mut model_changed = false;
        let mut cfg_dirty = false;

        Window::new("⚙ Anki — cartes en 1 clic et synchronisation")
            .open(&mut open)
            .resizable(false)
            .default_width(470.0)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(BG_PANEL)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("✨ Prêt à l'emploi (aucune configuration requise)")
                                .strong()
                                .color(ACCENT_GREEN),
                        );
                        ui.label(
                            RichText::new(
                                "1. Ouvre Anki avec l'extension AnkiConnect (code : 2055492159).\n2. Clique sur « 📸 + Anki » : Mirukana crée la carte avec la capture de la scène, l'extrait audio et la phrase surlignée.",
                            )
                            .size(12.5)
                            .color(TEXT_MUTED),
                        );
                    });

                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    ui.label("Paquet Anki :");
                    if ui.text_edit_singleline(&mut self.anki_cfg.deck_name).changed() {
                        cfg_dirty = true;
                    }
                    if !self.anki_decks.is_empty() {
                        ComboBox::from_id_salt("anki_deck_pick")
                            .selected_text("Choisir")
                            .width(90.0)
                            .show_ui(ui, |ui| {
                                for d in &self.anki_decks {
                                    if ui
                                        .selectable_label(&self.anki_cfg.deck_name == d, d)
                                        .clicked()
                                    {
                                        self.anki_cfg.deck_name = d.clone();
                                        cfg_dirty = true;
                                    }
                                }
                            });
                    }
                });

                ui.add_space(4.0);
                if ui
                    .checkbox(
                        &mut self.anki_cfg.include_screenshot,
                        "📸 Joindre la capture de la scène",
                    )
                    .changed()
                {
                    cfg_dirty = true;
                }
                if ui
                    .checkbox(
                        &mut self.anki_cfg.include_audio,
                        "🔊 Joindre l'extrait audio de la réplique",
                    )
                    .changed()
                {
                    cfg_dirty = true;
                }
                if ui
                    .checkbox(
                        &mut self.anki_cfg.auto_model,
                        "🪄 Utiliser le type de note « Mirukana Immersion » prêt à l'emploi (recommandé)",
                    )
                    .changed()
                {
                    cfg_dirty = true;
                }

                if !self.anki_cfg.auto_model {
                    ui.separator();
                    egui::Grid::new("anki_custom_grid")
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Type de note :");
                            ComboBox::from_id_salt("anki_model_pick")
                                .selected_text(if self.anki_cfg.custom_model_name.is_empty() {
                                    "Clique sur Tester…"
                                } else {
                                    &self.anki_cfg.custom_model_name
                                })
                                .width(220.0)
                                .show_ui(ui, |ui| {
                                    for m in &self.anki_models {
                                        if ui
                                            .selectable_label(
                                                &self.anki_cfg.custom_model_name == m,
                                                m,
                                            )
                                            .clicked()
                                        {
                                            self.anki_cfg.custom_model_name = m.clone();
                                            model_changed = true;
                                            cfg_dirty = true;
                                        }
                                    }
                                });
                            ui.end_row();

                            for (label, field_ref, salt) in [
                                ("Word Field:", &mut self.anki_cfg.word_field, "f_word"),
                                ("Reading Field:", &mut self.anki_cfg.reading_field, "f_read"),
                                ("Sentence Field:", &mut self.anki_cfg.sentence_field, "f_sent"),
                                ("Meaning Field:", &mut self.anki_cfg.meaning_field, "f_mean"),
                                ("Picture Field:", &mut self.anki_cfg.picture_field, "f_pic"),
                                ("Audio Field:", &mut self.anki_cfg.audio_field, "f_audio"),
                            ] {
                                ui.label(label);
                                ComboBox::from_id_salt(salt)
                                    .selected_text(if field_ref.is_empty() {
                                        "(Aucun / automatique)"
                                    } else {
                                        field_ref.as_str()
                                    })
                                    .width(220.0)
                                    .show_ui(ui, |ui| {
                                        if ui
                                            .selectable_label(field_ref.is_empty(), "(Aucun)")
                                            .clicked()
                                        {
                                            field_ref.clear();
                                            cfg_dirty = true;
                                        }
                                        for f in &self.anki_fields {
                                            if ui.selectable_label(field_ref == f, f).clicked() {
                                                *field_ref = f.clone();
                                                cfg_dirty = true;
                                            }
                                        }
                                    });
                                ui.end_row();
                            }
                        });
                }

                ui.separator();
                ui.horizontal(|ui| {
                    let syncing = self.anki_sync_rx.is_some();
                    if ui
                        .add_enabled(
                            !syncing,
                            Button::new(if syncing {
                                "⏳ Import…"
                            } else {
                                "🔄 Importer le vocabulaire Anki existant"
                            }),
                        )
                        .on_hover_text(
                            "Lit tes notes Anki pour calculer tout de suite le % de compréhension et les répliques i+1",
                        )
                        .clicked()
                    {
                        trigger_vocab_import = true;
                    }
                    ui.label(
                        RichText::new(format!("{} mots suivis", self.db.known_word_count()))
                            .size(12.0)
                            .color(ACCENT_GREEN),
                    );
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("🔌 Tester et synchroniser").clicked() {
                        sync_anki_lists = true;
                    }
                    ui.label(RichText::new("Adresse :").size(12.0).color(TEXT_MUTED));
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut self.anki_cfg.addr)
                                .desired_width(115.0),
                        )
                        .changed()
                    {
                        cfg_dirty = true;
                    }
                });
            });

        self.show_anki_modal = open;

        if trigger_vocab_import {
            self.trigger_anki_vocab_sync(ctx);
        }

        if sync_anki_lists {
            let client = AnkiClient::new(&self.anki_cfg.addr);
            match client.ping() {
                Ok(v) => {
                    self.anki_decks = client.deck_names().unwrap_or_default();
                    self.anki_models = client.model_names().unwrap_or_default();
                    if !self.anki_cfg.custom_model_name.is_empty() {
                        self.anki_fields = client
                            .model_field_names(&self.anki_cfg.custom_model_name)
                            .unwrap_or_default();
                    }
                    self.show_toast(format!(
                        "Connecté à AnkiConnect (v{v}) — {} paquet(s) détecté(s) !",
                        self.anki_decks.len()
                    ));
                }
                Err(e) => self.show_toast(format!("{e}")),
            }
        } else if model_changed {
            let client = AnkiClient::new(&self.anki_cfg.addr);
            self.anki_fields = client
                .model_field_names(&self.anki_cfg.custom_model_name)
                .unwrap_or_default();
        }

        if cfg_dirty {
            self.save_anki_config();
        }
    }

    fn render_toast(&self, ctx: &egui::Context) {
        let Some((msg, _)) = &self.toast_msg else {
            return;
        };
        Area::new(Id::unique("mirukana_toast"))
            .order(Order::Tooltip)
            .movable(false)
            .anchor(Align2::LEFT_TOP, Vec2::new(16.0, 52.0))
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(BG_ELEVATED)
                    .stroke(Stroke::new(1.0, ACCENT_PRIMARY))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.label(RichText::new(msg).size(13.5).color(TEXT_MAIN));
                    });
            });
    }
}

impl eframe::App for MirukanaApp {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if !self.mpv_init_attempted {
            self.try_init_mpv(&ctx, frame);
        }

        self.handle_shortcuts(&ctx);
        self.tick_timers_and_mpv(&ctx, frame);

        let is_fs = self.is_fullscreen(&ctx);

        // En plein écran : ZÉRO barre latérale/haute/basse qui redimensionne la vidéo !
        if !is_fs && self.view != AppView::Discover {
            Panel::top("top_bar")
                .frame(
                    Frame::NONE
                        .fill(BG_PANEL)
                        .inner_margin(Margin::symmetric(12, 8)),
                )
                .show(ui, |ui| {
                    self.render_top_bar(ui);
                });

            if self.view == AppView::Player {
                Panel::bottom("bottom_transport")
                    .frame(
                        Frame::NONE
                            .fill(BG_PANEL)
                            .inner_margin(Margin::symmetric(14, 8)),
                    )
                    .show(ui, |ui| {
                        self.render_bottom_transport(ui);
                    });

                let mut show_transcript = self.show_transcript;
                Panel::right("transcript_panel")
                    .default_size(340.0)
                    .min_size(240.0)
                    .max_size(520.0)
                    .frame(
                        Frame::NONE
                            .fill(BG_PANEL)
                            .inner_margin(Margin::symmetric(10, 8)),
                    )
                    .show_collapsible(ui, &mut show_transcript, |ui| {
                        self.render_transcript_sidebar(ui);
                    });
                self.show_transcript = show_transcript;
            }
        }

        CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::BLACK).inner_margin(Margin::ZERO))
            .show(ui, |ui| match self.view {
                AppView::Player => self.render_video_and_subtitles(ui, frame),
                AppView::Discover => self.render_discover_view(ui),
            });

        self.render_fullscreen_bottom_dock(&ctx);
        self.render_jiten_popup(&ctx);
        if !is_fs {
            self.stream.render_picker_window(&ctx);
            let mut jimaku = self.settings.jimaku_api_key.clone();
            if self.stream.render_settings_window(&ctx, &mut jimaku) {
                self.settings.jimaku_api_key = jimaku;
                self.save_settings();
            }
            if self.stream.prefs_dirty {
                self.stream.prefs_dirty = false;
                self.settings.stream_prefs = self.stream.prefs.clone();
                self.save_settings();
            }
            self.render_online_subs_window(&ctx);
            self.render_tracks_window(&ctx);
            self.render_anki_settings_window(&ctx);
            self.render_toast(&ctx);
        }
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        self.record_watch_progress();
        self.stream.stop_all();
        self.save_settings();
        if let (Some(gl), Some(mpv)) = (gl, self.mpv.as_mut()) {
            mpv.destroy_gl(gl);
        }
    }
}

/// The hidden translation strip under the Japanese subtitle: a dim pill that reveals the
/// full-sentence translation while the pointer is over it. Returns (hovered, retry requested).
fn translation_strip(ui: &mut Ui, view: &TransState, max_w: f32, scale: f32, hover_only: bool) -> (bool, bool) {
    // (the line under a subtitle drawn by the application itself; the official overlay uses `translation_line`)
    let font = FontId::proportional(18.0 * scale.min(1.35));
    let (text, ready) = match view {
        TransState::Ready(t) => (t.clone(), true),
        TransState::Pending => ("Traduction…".to_string(), false),
        TransState::Failed(_) => ("Traduction indisponible — clique pour réessayer".to_string(), false),
    };
    let galley = ui.painter().layout(text, font, Color32::WHITE, (max_w - 40.0).max(160.0));
    let size = Vec2::new((galley.size().x + 28.0).max(120.0), galley.size().y + 10.0);
    let sense = if matches!(view, TransState::Failed(_)) { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let resp = if let TransState::Failed(e) = view { resp.on_hover_text(e.clone()) } else { resp };
    // hover-only mode: nothing is drawn until the pointer is on the subtitle (the caller turns `hover_only` off then) or here
    if hover_only && !resp.hovered() {
        return (false, false);
    }
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), Color32::from_black_alpha(34)); // barely there
    paint_outlined_galley(painter, rect.center() - galley.size() / 2.0, galley, Color32::from_white_alpha(if ready { 235 } else { 150 }), 1.1);
    if matches!(view, TransState::Failed(_)) && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (resp.hovered(), resp.clicked())
}

/// Translation line of the official overlay. It sits at the very bottom of the picture with the subtitle just above it;
/// when the subtitle itself is at the bottom edge it goes right under the subtitle if there is room, above it otherwise.
/// The backdrop is nearly transparent and the text outlined so it never breaks the immersion. With `hover_only` nothing is
/// drawn until the pointer is over the subtitle or the line itself. Returns (pointer on it, retry requested).
fn translation_line(ui: &mut Ui, view: &TransState, video: Rect, sub_rect: Rect, hover_only: bool) -> (bool, bool) {
    let fs = (video.height() / 720.0 * 19.0).clamp(14.0, 30.0);
    let (text, ready, failed) = match view {
        TransState::Ready(t) => (t.clone(), true, false),
        TransState::Pending => ("Traduction…".to_string(), false, false),
        TransState::Failed(_) => ("Traduction indisponible — clique pour réessayer".to_string(), false, true),
    };
    let max_w = (video.width() - 80.0).clamp(260.0, 1200.0);
    let galley = ui.painter().layout(text, FontId::proportional(fs), Color32::WHITE, max_w - 28.0);
    let size = Vec2::new(galley.size().x + 28.0, galley.size().y + 10.0);
    let mut top = video.max.y - 4.0 - size.y;
    let sub_zone = sub_rect.expand2(Vec2::new(0.0, 1.0));
    let at = |top: f32| Rect::from_min_size(Pos2::new(video.center().x - size.x / 2.0, top), size);
    if at(top).intersects(sub_zone) {
        top = if sub_rect.max.y + 3.0 + size.y <= video.max.y { (video.max.y - size.y).min(sub_rect.max.y + 3.0).max(sub_rect.max.y + 3.0) } else { sub_rect.min.y - 3.0 - size.y };
    }
    let rect = at(top);
    let pointer = ui.ctx().pointer_hover_pos();
    let on_sub = pointer.is_some_and(|p| sub_rect.expand2(Vec2::new(10.0, 8.0)).contains(p));
    let on_line = pointer.is_some_and(|p| rect.contains(p));
    if hover_only && !(on_sub || on_line) {
        return (false, false);
    }
    let painter = ui.ctx().layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("translation_line")));
    painter.rect_filled(rect, CornerRadius::same(8), Color32::from_black_alpha(30));
    paint_outlined_galley(&painter, rect.center() - galley.size() / 2.0, galley, Color32::from_white_alpha(if ready { 232 } else { 150 }), (fs / 17.0).max(1.0));
    let mut retry = false;
    if failed {
        let resp = ui.interact(rect, ui.scope_id().with("translation_retry"), Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        retry = resp.clicked();
    }
    (on_line, retry)
}

/// Découpe une lecture japonaise en moras (en rattachant les petits ゃ/ゅ/ょ/ぁ/ぃ/ぅ/ぇ/ぉ à la mora précédente).
fn split_moras(reading: &str) -> Vec<String> {
    let hira = katakana_to_hiragana(reading);
    let mut moras: Vec<String> = Vec::new();
    for ch in hira.chars() {
        let is_glide = matches!(
            ch,
            'ゃ' | 'ゅ' | 'ょ' | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'ゎ'
        );
        if is_glide && let Some(prev) = moras.last_mut() {
            prev.push(ch);
        } else {
            moras.push(ch.to_string());
        }
    }
    moras
}

/// Calcule les hauteurs Haut(true)/Bas(false) pour N moras + la particule finale `が`.
fn pitch_pattern_levels(mora_count: usize, downstep: u8) -> Vec<bool> {
    if mora_count == 0 {
        return Vec::new();
    }
    let total = mora_count + 1;
    let mut levels = Vec::with_capacity(total);
    let ds = downstep as usize;

    for i in 0..total {
        let is_high = match ds {
            0 => i > 0,                // Heiban : Bas puis tout Haut (y compris particule)
            1 => i == 0,               // Atamadaka : Haut puis tout Bas
            k => i > 0 && i < k,       // Nakadaka / Odaka : Bas, Haut jusqu'au k-ième, puis Bas
        };
        levels.push(is_high);
    }
    levels
}

/// Dessine le diagramme de courbe de Pitch Accent style Kanjium / Yomitan.
fn render_pitch_accent_diagram(ui: &mut Ui, reading: &str, accents: &[u8]) {
    let moras = split_moras(reading);
    if moras.is_empty() {
        return;
    }

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        for &acc in accents.iter().take(3) {
            let levels = pitch_pattern_levels(moras.len(), acc);
            let step_w = 20.0f32;
            let total_w = (levels.len() as f32) * step_w + 6.0;
            let total_h = 36.0f32;

            let pattern_label = match acc {
                0 => "[0] 平板".to_string(),
                1 => "[1] 頭高".to_string(),
                k if k as usize == moras.len() => format!("[{k}] 尾高"),
                k => format!("[{k}] 中高"),
            };

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(pattern_label)
                        .size(11.5)
                        .strong()
                        .color(ACCENT_GOLD),
                );
                let (rect, _) = ui.allocate_exact_size(Vec2::new(total_w, total_h), Sense::hover());
                let painter = ui.painter();

                let y_high = rect.min.y + 7.0;
                let y_low = rect.min.y + 19.0;
                let points: Vec<Pos2> = levels
                    .iter()
                    .enumerate()
                    .map(|(i, &high)| {
                        Pos2::new(
                            rect.min.x + (i as f32 + 0.5) * step_w,
                            if high { y_high } else { y_low },
                        )
                    })
                    .collect();

                for win in points.windows(2) {
                    painter.line_segment([win[0], win[1]], Stroke::new(1.8, ACCENT_PRIMARY));
                }

                for (i, pt) in points.iter().enumerate() {
                    let is_particle = i == moras.len();
                    if is_particle {
                        painter.circle_stroke(*pt, 3.2, Stroke::new(1.5, TEXT_MUTED));
                    } else {
                        painter.circle_filled(*pt, 3.4, ACCENT_PRIMARY);
                    }
                    let txt = if is_particle {
                        "が"
                    } else {
                        moras[i].as_str()
                    };
                    painter.text(
                        Pos2::new(pt.x, rect.min.y + 29.0),
                        Align2::CENTER_CENTER,
                        txt,
                        FontId::proportional(11.0),
                        if is_particle { TEXT_MUTED } else { TEXT_MAIN },
                    );
                }
            });
        }
    });
}

struct SpanGalley {
    main_galley: Arc<Galley>,
    ruby_galley: Option<Arc<Galley>>,
    width: f32,
}

struct TokenLayoutItem {
    tok_idx: usize,
    spans: Vec<SpanGalley>,
    width: f32,
}

struct SubtitleVisualRow {
    items: Vec<TokenLayoutItem>,
    total_width: f32,
    ruby_height: f32,
    main_height: f32,
}

fn layout_classic_subtitle_rows(
    painter: &Painter,
    tokens: &[JpToken],
    show_furigana: bool,
    scale: f32,
    max_width: f32,
) -> Vec<SubtitleVisualRow> {
    let main_font = FontId::proportional(27.0 * scale);
    let ruby_font = FontId::proportional(12.0 * scale);

    let mut rows: Vec<SubtitleVisualRow> = Vec::new();
    let mut cur_items: Vec<TokenLayoutItem> = Vec::new();
    let mut cur_w = 0.0f32;
    let mut cur_ruby_h = 0.0f32;
    let mut cur_main_h = 0.0f32;

    let flush_row = |rows: &mut Vec<SubtitleVisualRow>,
                     items: &mut Vec<TokenLayoutItem>,
                     w: &mut f32,
                     rh: &mut f32,
                     mh: &mut f32| {
        if !items.is_empty() {
            rows.push(SubtitleVisualRow {
                items: std::mem::take(items),
                total_width: *w,
                ruby_height: *rh,
                main_height: *mh,
            });
            *w = 0.0;
            *rh = 0.0;
            *mh = 0.0;
        }
    };

    for (tok_idx, tok) in tokens.iter().enumerate() {
        if tok.surface.contains('\n') && tok.surface.trim().is_empty() {
            flush_row(&mut rows, &mut cur_items, &mut cur_w, &mut cur_ruby_h, &mut cur_main_h);
            continue;
        }

        let mut spans = Vec::with_capacity(tok.ruby_spans.len());
        let mut tok_w = 0.0f32;
        let mut tok_rh = 0.0f32;
        let mut tok_mh = 0.0f32;

        for sp in &tok.ruby_spans {
            let clean_text = sp.text.replace('\n', "");
            if clean_text.is_empty() {
                continue;
            }
            let mg = painter.layout_no_wrap(clean_text, main_font.clone(), Color32::WHITE);
            let rg = if show_furigana {
                sp.ruby.as_ref().map(|r| {
                    painter.layout_no_wrap(r.clone(), ruby_font.clone(), Color32::WHITE)
                })
            } else {
                None
            };

            let mw = mg.size().x;
            let mh = mg.size().y;
            let (rw, rh) = rg
                .as_ref()
                .map_or((0.0, 0.0), |g| (g.size().x + 2.0 * scale, g.size().y));

            let sw = mw.max(rw);
            tok_w += sw;
            tok_mh = tok_mh.max(mh);
            tok_rh = tok_rh.max(rh);

            spans.push(SpanGalley {
                main_galley: mg,
                ruby_galley: rg,
                width: sw,
            });
        }

        if spans.is_empty() {
            continue;
        }

        if !cur_items.is_empty() && cur_w + tok_w > max_width {
            flush_row(&mut rows, &mut cur_items, &mut cur_w, &mut cur_ruby_h, &mut cur_main_h);
        }

        cur_w += tok_w;
        cur_ruby_h = cur_ruby_h.max(tok_rh);
        cur_main_h = cur_main_h.max(tok_mh);
        cur_items.push(TokenLayoutItem {
            tok_idx,
            spans,
            width: tok_w,
        });
    }

    flush_row(&mut rows, &mut cur_items, &mut cur_w, &mut cur_ruby_h, &mut cur_main_h);
    rows
}

fn paint_outlined_galley(
    painter: &Painter,
    pos: Pos2,
    galley: Arc<Galley>,
    fill_color: Color32,
    stroke_px: f32,
) {
    let shadow_col = Color32::from_rgba_unmultiplied(0, 0, 0, 175);
    painter.galley_with_override_text_color(
        pos + Vec2::new(stroke_px * 0.9, stroke_px * 1.15),
        Arc::clone(&galley),
        shadow_col,
    );

    let outline_col = Color32::from_rgba_unmultiplied(0, 0, 0, 248);
    let d = stroke_px;
    let diag = stroke_px * 0.72;
    for &(dx, dy) in &[
        (-d, 0.0),
        (d, 0.0),
        (0.0, -d),
        (0.0, d),
        (-diag, -diag),
        (diag, -diag),
        (-diag, diag),
        (diag, diag),
    ] {
        painter.galley_with_override_text_color(
            pos + Vec2::new(dx, dy),
            Arc::clone(&galley),
            outline_col,
        );
    }

    painter.galley_with_override_text_color(pos, galley, fill_color);
}

#[cfg(test)]
mod translation_visual {
    use super::*;
    use egui_kittest::Harness;

    #[test]
    #[ignore]
    fn strip_states() {
        let mut h = Harness::builder().with_size(Vec2::new(900.0, 260.0)).wgpu().build_ui(|ui| {
            ui.ctx().set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
            ui.painter().rect_filled(ui.max_rect(), 0.0, Color32::from_rgb(60, 90, 70));
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                translation_strip(ui, &TransState::Ready("I'm so hungry I could eat a whole horse right now.".into()), 800.0, 1.0, false);
                ui.add_space(8.0);
                translation_strip(ui, &TransState::Pending, 800.0, 1.0, false);
                ui.add_space(8.0);
                translation_strip(ui, &TransState::Failed("offline".into()), 800.0, 1.0, false);
            });
        });
        h.step();
        h.step();
        let dir = std::env::var("MIRUKANA_SHOT_DIR").unwrap_or_else(|_| "/tmp".into());
        h.render().unwrap().save(format!("{dir}/strip.png")).unwrap();
        h.hover_at(egui::pos2(450.0, 30.0));
        h.step();
        h.step();
        h.render().unwrap().save(format!("{dir}/strip_hover.png")).unwrap();
    }
}

#[cfg(test)]
mod classic_visual {
    use super::*;
    use egui_kittest::Harness;

    #[test]
    #[ignore]
    fn classic_line() {
        let mut h = Harness::builder().with_size(Vec2::new(1000.0, 220.0)).wgpu().build_ui(|ui| {
            ui.ctx().set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
            ui.painter().rect_filled(ui.max_rect(), 0.0, Color32::from_rgb(70, 110, 150));
            for (i, text) in ["Je suis tellement affamé que je pourrais manger un cheval entier.\nAttends-moi !", "Я так голоден, что мог бы съесть целую лошадь."].iter().enumerate() {
                let mut job = egui::text::LayoutJob::single_section(
                    text.to_string(),
                    egui::TextFormat::simple(FontId::proportional(27.0), Color32::WHITE),
                );
                job.wrap.max_width = 800.0;
                job.halign = Align::Center;
                let galley = ui.painter().layout_job(job);
                let pos = Pos2::new(500.0, 70.0 + 100.0 * i as f32 - galley.size().y / 2.0);
                paint_outlined_galley(ui.painter(), pos, galley, Color32::WHITE, 2.0);
            }
        });
        h.step();
        h.step();
        let dir = std::env::var("MIRUKANA_SHOT_DIR").unwrap_or_else(|_| "/tmp".into());
        h.render().unwrap().save(format!("{dir}/classic.png")).unwrap();
    }
}

/// `mirukana <video> [subtitles]`: what the system passes when a video is opened with the application.
fn parse_open_args() -> Option<(PathBuf, Option<PathBuf>)> {
    let mut args = std::env::args().skip(1).filter(|a| !a.starts_with("--"));
    let video = PathBuf::from(args.next()?);
    video.is_file().then(|| (video, args.next().map(PathBuf::from).filter(|p| p.is_file())))
}

/// A subtitle file with the video's name (`Episode 01.mkv` → `Episode 01.ja.srt`, `.jp.ass`, `.srt`, `.ass`…), Japanese ones first.
fn neighbour_subtitle(video: &Path) -> Option<PathBuf> {
    let dir = video.parent()?;
    let stem = video.file_stem()?.to_string_lossy().to_string();
    let mut found: Vec<(u8, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter_map(|p| {
            let name = p.file_name()?.to_string_lossy().to_string();
            let rest = name.strip_prefix(&stem)?;
            let ext = p.extension()?.to_string_lossy().to_ascii_lowercase();
            if !matches!(ext.as_str(), "srt" | "ass" | "ssa" | "vtt") {
                return None;
            }
            let tag = rest.to_ascii_lowercase();
            let rank = if tag.contains(".ja") || tag.contains(".jp") || tag.contains("jpn") { 0 } else if tag.starts_with('.') && tag.matches('.').count() == 1 { 1 } else { 2 };
            Some((rank, p))
        })
        .collect();
    found.sort();
    found.into_iter().next().map(|(_, p)| p)
}
