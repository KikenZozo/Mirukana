//! Configuration: a `config.toml` file, with environment overrides. Unknown keys are refused, so an option that is not implemented
//! (e.g. `jellyfin_url`, `plex_url`) is an error instead of being silently ignored.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The folder that holds your videos. Required.
    pub library_path: PathBuf,
    /// Address to listen on. Default: loopback only (the files are served to this machine only).
    #[serde(default = "default_bind")]
    pub bind: String,
    #[serde(default = "default_port")]
    pub port: u16,
    /// 1 = only the files directly inside `library_path` (default); 2 = one level of sub-folders, and so on.
    #[serde(default = "default_depth")]
    pub max_depth: usize,
    /// Where extracted posters are cached (default: the system temp directory).
    #[serde(default)]
    pub cache_dir: Option<PathBuf>,
    /// Web origins allowed to READ the catalogue (CORS). The desktop application does not need CORS; add the origin of the web
    /// version here if you use it (e.g. `http://localhost:8080`).
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    /// Host names accepted in the `Host` header (anti DNS-rebinding). Default: loopback names with the configured port.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Optional explicit links `AniList id -> file` (relative to `library_path`), so the application's "Sources" screen finds the
    /// file for a title: `[anilist]` table, e.g. `1535 = "Death Note - 01.mkv"`. A file name containing `anilist-1535` also works.
    #[serde(default)]
    pub anilist: BTreeMap<String, String>,
}

fn default_bind() -> String {
    "127.0.0.1".into()
}
fn default_port() -> u16 {
    7100
}
fn default_depth() -> usize {
    1
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut c: Config = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        c.apply_env();
        c.validate()?;
        Ok(c)
    }

    /// `IMMERSION_LOCAL_LIBRARY_PATH` and `IMMERSION_LOCAL_LIBRARY_PORT` override the file.
    pub fn apply_env(&mut self) {
        if let Ok(p) = std::env::var("IMMERSION_LOCAL_LIBRARY_PATH") {
            if !p.trim().is_empty() {
                self.library_path = PathBuf::from(p);
            }
        }
        if let Some(port) = std::env::var("IMMERSION_LOCAL_LIBRARY_PORT").ok().and_then(|p| p.parse().ok()) {
            self.port = port;
        }
    }

    /// Built from the environment only (no file): `IMMERSION_LOCAL_LIBRARY_PATH` is then required.
    pub fn from_env() -> Result<Config, String> {
        let path = std::env::var("IMMERSION_LOCAL_LIBRARY_PATH").map_err(|_| "set IMMERSION_LOCAL_LIBRARY_PATH or pass a config.toml".to_string())?;
        let mut c = Config::new(PathBuf::from(path));
        c.apply_env();
        c.validate()?;
        Ok(c)
    }

    pub fn new(library_path: PathBuf) -> Config {
        Config {
            library_path,
            bind: default_bind(),
            port: default_port(),
            max_depth: default_depth(),
            cache_dir: None,
            allowed_origins: Vec::new(),
            allowed_hosts: Vec::new(),
            anilist: BTreeMap::new(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.library_path.is_dir() {
            return Err(format!("library_path is not a folder: {}", self.library_path.display()));
        }
        if self.max_depth == 0 {
            return Err("max_depth must be at least 1".into());
        }
        Ok(())
    }
}
