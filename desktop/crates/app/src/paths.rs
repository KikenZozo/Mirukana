use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use mirukana_jp_core::{DictLanguage, JpDatabase};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WhisperModelChoice {
    Base,
    Small,
}

impl WhisperModelChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Base => "Base (~148 MB, fast)",
            Self::Small => "Small (~488 MB, accurate)",
        }
    }

    pub fn filename(self) -> &'static str {
        match self {
            Self::Base => "ggml-base.bin",
            Self::Small => "ggml-small.bin",
        }
    }

    pub fn download_url(self) -> &'static str {
        match self {
            Self::Base => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
            Self::Small => {
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin"
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchEntry {
    pub pos_sec: f64,
    pub duration_sec: f64,
    pub updated_at: u64,
}

impl WatchEntry {
    pub fn progress_fraction(&self) -> f32 {
        if self.duration_sec <= 1.0 {
            0.0
        } else {
            (self.pos_sec / self.duration_sec).clamp(0.0, 1.0) as f32
        }
    }

    pub fn is_finished(&self) -> bool {
        self.duration_sec > 30.0 && self.pos_sec >= self.duration_sec * 0.90
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    pub subtitle_scale: f32,
    pub volume: f64,
    pub speed: f64,
    pub show_furigana: bool,
    pub pause_on_word_hover: bool,
    pub auto_pause_line_end: bool,
    pub show_translation: bool,
    /// The translation line stays dim until hovered (spoiler-free reading); off = always readable.
    pub translation_hover_only: bool,
    /// mpv paints the subtitle file exactly as authored (ASS styles); Mirukana only makes the words clickable.
    pub official_subs: bool,
    /// Keep the subtitle file's own look (bold, huge, coloured styles). Off by default: one natural look for every file.
    pub original_sub_style: bool,
    pub sub_lang: crate::sublang::SubLang,
    /// Subtitle time shift (seconds) remembered per episode.
    pub sub_offsets: HashMap<String, f64>,
    /// Deep-synced subtitle file remembered per episode.
    pub synced_subs: HashMap<String, PathBuf>,
    pub dict_language: DictLanguage,
    pub whisper_model: WhisperModelChoice,
    pub jimaku_api_key: String,
    pub watch_history: HashMap<String, WatchEntry>,
    pub recent: Vec<crate::streaming::RecentEntry>,
    pub stream_prefs: mirukana_stream::StreamPrefs,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            subtitle_scale: 1.0,
            volume: 100.0,
            speed: 1.0,
            show_furigana: true,
            pause_on_word_hover: true,
            auto_pause_line_end: false,
            show_translation: true,
            translation_hover_only: false,
            official_subs: true,
            original_sub_style: false,
            sub_lang: crate::sublang::SubLang::Japanese,
            sub_offsets: HashMap::new(),
            synced_subs: HashMap::new(),
            dict_language: DictLanguage::French,
            whisper_model: WhisperModelChoice::Small,
            jimaku_api_key: String::new(),
            watch_history: HashMap::new(),
            recent: Vec::new(),
            stream_prefs: mirukana_stream::StreamPrefs::default(),
        }
    }
}

pub struct AppPaths {
    pub data_dir: PathBuf,
}

impl AppPaths {
    /// Initializes `%APPDATA%\Mirukana` (or platform equivalent) and copies/upgrades
    /// the pre-indexed `mirukana_vocab.sqlite3` database found next to the executable.
    pub fn init() -> Result<Self> {
        let base = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
        let data_dir = base.join("Mirukana");
        fs::create_dir_all(&data_dir)
            .with_context(|| format!("Failed to create {:?}", data_dir))?;

        let paths = Self { data_dir };
        fs::create_dir_all(paths.whisper_dir())?;
        fs::create_dir_all(paths.posters_dir())?;
        fs::create_dir_all(paths.cache_dir())?;

        paths.migrate_bundled_db_if_needed();
        paths.migrate_legacy_anki_cfg_if_needed();
        Ok(paths)
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("mirukana_vocab.sqlite3")
    }

    pub fn settings_path(&self) -> PathBuf {
        self.data_dir.join("settings.json")
    }

    pub fn anki_cfg_path(&self) -> PathBuf {
        self.data_dir.join("anki.json")
    }

    pub fn whisper_dir(&self) -> PathBuf {
        self.data_dir.join("whisper")
    }

    pub fn posters_dir(&self) -> PathBuf {
        self.data_dir.join("posters")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache")
    }

    /// Temporary torrent data (wiped at every launch: streaming leaves nothing behind).
    pub fn stream_cache_dir(&self) -> PathBuf {
        self.data_dir.join("stream_cache")
    }

    pub fn sub_cache_dir(&self) -> PathBuf {
        self.cache_dir().join("subs")
    }

    pub fn kitsunekko_cache_path(&self) -> PathBuf {
        self.cache_dir().join("kitsunekko_index.json")
    }

    pub fn load_settings(&self) -> UserSettings {
        fs::read_to_string(self.settings_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &UserSettings) {
        if let Ok(json) = serde_json::to_string_pretty(settings) {
            let _ = fs::write(self.settings_path(), json);
        }
    }

    fn migrate_bundled_db_if_needed(&self) {
        let dest = self.db_path();
        let mut candidates = vec![PathBuf::from("mirukana_vocab.sqlite3")];
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            candidates.push(dir.join("mirukana_vocab.sqlite3"));
            candidates.push(dir.join("../Resources/mirukana_vocab.sqlite3")); // macOS .app bundle
        }
        for src in candidates {
            if src.exists()
                && fs::metadata(&src).map(|m| m.len() > 100_000).unwrap_or(false)
            {
                if !dest.exists() {
                    if fs::copy(&src, &dest).is_ok() {
                        log::info!("Dictionary database copied to {:?}", dest);
                        break;
                    }
                } else if matches!(
                    JpDatabase::migrate_bundled_db_preserving_vocab(&src, &dest, 2),
                    Ok(true)
                ) {
                    log::info!("Dictionary database upgraded to v2 at {:?}", dest);
                    break;
                }
            }
        }
    }

    fn migrate_legacy_anki_cfg_if_needed(&self) {
        let dest = self.anki_cfg_path();
        if dest.exists() {
            return;
        }
        let legacy = Path::new("mirukana_anki.json");
        if legacy.exists() {
            let _ = fs::copy(legacy, dest);
        }
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
