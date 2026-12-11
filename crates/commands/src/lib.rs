//! # immersion-commands
//!
//! The **command layer**: everything the UI can ask, as one function — [`App::invoke`]`(command, json) -> json` — over
//! the portable `immersion-core`. The desktop shell (Tauri) and the web build (wasm-bindgen) both delegate here; neither
//! contains routing, serialisation or error handling of its own. No Tauri, no OS: all I/O goes through the platform traits.
//!
//! Contract (unchanged from the Tauri commands): arguments are a JSON object (camelCase or snake_case keys), the answer is
//! JSON ≤ 1 MiB, errors are plain strings (`supporter_feature:<key>` for a locked Supporter feature).
//! Commands that need a native dialog or the file system (`library_choose_folder`, `dictionary_import`, `update_*`) stay
//! in the shell.

use std::sync::{Arc, RwLock};

use addon_protocol::{AddonClient, ClientConfig};
use immersion_core::addons::AddonManager;
use immersion_core::anilist::{apply_filter, Catalog, Filter};
use immersion_core::cloud::CloudSettings;
use immersion_core::dict_install::{self, DictError};
use immersion_core::dictionary::{self, Dictionary};
use immersion_core::flashcards::{Flashcard, Flashcards};
use immersion_core::goals::{Goal, GoalKind, Goals, Period};
use immersion_core::idmap::{self, IdMap, Mapping};
use immersion_core::subsources::{self, SubSources, TitleNames};
use immersion_core::translate::{self, TranslateError, Translator};
use immersion_core::library::Library;
use immersion_core::profiles::{Profiles, DEFAULT_PROFILE_ID};
use immersion_core::stats::Stats;
use immersion_core::store::{self, Ctx, Db};
use immersion_core::study::{decode_bytes, pair_bilingual, parse_subtitles};
use immersion_core::stream_filters::{apply, StreamFilter};
use immersion_core::{anki, flags, grammar, ipc_guard};
use immersion_platform::{Clock, EventSink, HttpClient, HttpOptions};
use licensing::{evaluate, machine_hash, Feature, FeatureGate, LicenseStatus, CORE_FEATURES, SUPPORT_NOTICE_EN, SUPPORT_NOTICE_FR};
use serde_json::{json, Value};

mod license_storage;
pub use license_storage::{KvLicenseStorage, LicenseStorage};

type Res = Result<Value, String>;

fn e<T: std::fmt::Display>(x: T) -> String {
    x.to_string()
}

/// Environment lookup (development flags).
pub type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Build-time / host configuration (nothing here is a secret).
#[derive(Clone)]
pub struct Config {
    /// Ed25519 public key that verifies Supporter licences.
    pub license_public_key: [u8; 32],
    /// Development / tests: points the AniList catalogue to a mock.
    pub anilist_endpoint: Option<String>,
    /// Where AniList ids are translated to the ids addons understand (metadata service, never a source).
    pub id_map_endpoint: String,
    /// Online subtitle providers (searched only when the user asks).
    pub jimaku_endpoint: String,
    pub ajatt_endpoint: String,
    /// Machine translation service for one sentence (only ever called after the user's explicit opt-in).
    pub translate_endpoint: String,
    /// Where the project publishes the dictionary asset.
    pub dict_manifest_url: String,
    /// True for builds made with the insecure development keys (the UI shows a banner).
    pub dev_keys: bool,
    /// Environment lookup for development feature flags (`IMMERSION_FLAG_*`); `|_| None` on the web.
    pub env: EnvLookup,
    /// A random id for a fresh installation (the host supplies randomness).
    pub fresh_install_id: String,
}

impl Config {
    pub fn new(license_public_key: [u8; 32], fresh_install_id: String) -> Self {
        Self {
            license_public_key,
            anilist_endpoint: None,
            id_map_endpoint: idmap::DEFAULT_ENDPOINT.to_string(),
            translate_endpoint: translate::DEFAULT_ENDPOINT.to_string(),
            jimaku_endpoint: subsources::JIMAKU_ENDPOINT.to_string(),
            ajatt_endpoint: subsources::AJATT_ENDPOINT.to_string(),
            dict_manifest_url: dict_install::DEFAULT_MANIFEST_URL.to_string(),
            dev_keys: false,
            env: Arc::new(|_| None),
            fresh_install_id,
        }
    }
}

/// Everything the commands need. Build it with [`App::new`].
pub struct App {
    pub ctx: Ctx,
    pub db: Db,
    /// The dictionary lives in its own storage: immutable once installed, never rewritten by other writes.
    pub dictionary_db: Db,
    pub http: Arc<dyn HttpClient>,
    pub events: Arc<dyn EventSink>,
    pub addons: AddonManager,
    pub catalog: Catalog,
    pub idmap: IdMap,
    pub translator: Translator,
    pub subsources: SubSources,
    pub library: Library,
    pub profiles: Profiles,
    pub flashcards: Flashcards,
    pub stats: Stats,
    pub goals: Goals,
    pub cloud: CloudSettings,
    config: Config,
    license_storage: Arc<dyn LicenseStorage>,
    machine_hash: String,
    gate: RwLock<FeatureGate>,
}

impl App {
    /// Opens everything. Performs **no network request**. A missing, unreadable or invalid licence just means
    /// "no supporter features": the application starts normally.
    pub async fn new(
        config: Config,
        db: Db,
        dictionary_db: Db,
        http: Arc<dyn HttpClient>,
        clock: Arc<dyn Clock>,
        events: Arc<dyn EventSink>,
        license_storage: Arc<dyn LicenseStorage>,
    ) -> Result<App, String> {
        let now = clock.now_unix();
        store::init(&*db, now).await.map_err(e)?;
        let install_id = store::install_id(&*db, &config.fresh_install_id).await.map_err(e)?;
        let machine_hash = machine_hash(&install_id);
        let token = license_storage.load().await;
        let status = evaluate(&config.license_public_key, token.as_deref(), now, Some(&machine_hash));

        let ctx = Ctx::new(db.clone(), clock);
        let catalog = match &config.anilist_endpoint {
            Some(url) if !url.is_empty() => Catalog::with_endpoint(ctx.clone(), http.clone(), 24 * 3600, url),
            _ => Catalog::new(ctx.clone(), http.clone(), 24 * 3600),
        };
        let client = AddonClient::new(http.clone(), ClientConfig { timeout: std::time::Duration::from_secs(8), max_body_bytes: 2 * 1024 * 1024 });
        Ok(App {
            addons: AddonManager::new(ctx.clone(), client),
            catalog,
            idmap: IdMap::new(ctx.clone(), http.clone(), &config.id_map_endpoint),
            translator: Translator::new(ctx.clone(), http.clone(), &config.translate_endpoint),
            subsources: SubSources::new(ctx.clone(), http.clone(), &config.jimaku_endpoint, &config.ajatt_endpoint),
            library: Library::new(ctx.clone()),
            profiles: Profiles::new(ctx.clone()),
            flashcards: Flashcards::new(ctx.clone()),
            stats: Stats::new(ctx.clone()),
            goals: Goals::new(ctx.clone()),
            cloud: CloudSettings::new(ctx.clone()),
            ctx,
            db,
            dictionary_db,
            http,
            events,
            config,
            license_storage,
            machine_hash,
            gate: RwLock::new(FeatureGate::new(status)),
        })
    }

    pub fn gate(&self) -> FeatureGate {
        self.gate.read().expect("gate lock").clone()
    }

    pub fn license_status(&self) -> LicenseStatus {
        self.gate().status().clone()
    }

    /// The hash to give when asking for a licence tied to this installation.
    pub fn machine_hash(&self) -> &str {
        &self.machine_hash
    }

    /// The profile everything is currently scoped to.
    pub async fn active_profile(&self) -> i64 {
        self.profiles.active(&self.gate()).await.unwrap_or(DEFAULT_PROFILE_ID)
    }

    /// Verifies a licence key **offline** without storing it.
    pub fn check_license(&self, token: &str) -> LicenseStatus {
        evaluate(&self.config.license_public_key, Some(token.trim()), self.ctx.now(), Some(&self.machine_hash))
    }

    /// Stores and applies a licence key typed or pasted by the user (offline).
    pub async fn activate(&self, token: &str) -> Result<LicenseStatus, String> {
        let status = self.check_license(token);
        match &status {
            LicenseStatus::Active(_) | LicenseStatus::Expired(_) => self.license_storage.save(token.trim()).await?,
            LicenseStatus::Invalid(err) => return Err(err.to_string()),
            LicenseStatus::None => return Err("empty key".into()),
        }
        *self.gate.write().expect("gate lock") = FeatureGate::new(status.clone());
        Ok(status)
    }

    pub async fn deactivate(&self) -> Result<(), String> {
        self.license_storage.clear().await?;
        *self.gate.write().expect("gate lock") = FeatureGate::new(LicenseStatus::None);
        Ok(())
    }

    /// The installed dictionary, if any (opened on demand: nothing is held in memory).
    pub async fn dictionary(&self) -> Result<Option<Dictionary>, String> {
        let langs = self.dict_langs().await;
        Ok(Dictionary::open(self.dictionary_db.clone()).await.map_err(e)?.map(|d| d.with_languages(&langs)))
    }

    /// Display languages of the dictionary for the active profile, in order of preference (default: English).
    pub async fn dict_langs(&self) -> Vec<String> {
        let stored = self.profiles.get_pref(self.active_profile().await, "dict_langs").await.ok().flatten();
        stored
            .map(|s| s.split(',').map(String::from).collect::<Vec<_>>())
            .and_then(|l| dictionary::normalize_langs(&l).ok())
            .unwrap_or_else(|| vec![dictionary::FALLBACK_LANG.to_string()])
    }

    async fn pref_or(&self, key: &str, default: &str) -> String {
        self.profiles.get_pref(self.active_profile().await, key).await.ok().flatten().unwrap_or_else(|| default.to_string())
    }

    async fn jimaku_key(&self) -> Option<String> {
        self.db.get_setting("jimaku_key").await.ok().flatten().filter(|k| !k.is_empty())
    }

    async fn machine_consented(&self) -> bool {
        self.pref_or("machine_consent", "0").await == "1"
    }

    async fn translate_prefs(&self) -> Res {
        self.ok(json!({
            "overlay": self.pref_or("overlay", "0").await == "1",
            "target": self.pref_or("translate_target", "fr").await,
            "machine": self.machine_consented().await,
            "auto": self.machine_consented().await && self.pref_or("machine_auto", "0").await == "1",
            "provider": translate::PROVIDER_NAME,
            "max_bytes": translate::MAX_TEXT_BYTES,
        }))
    }

    fn ok<T: serde::Serialize>(&self, v: T) -> Res {
        serde_json::to_value(ipc_guard::guarded(v)?).map_err(e)
    }

    /// The single entry point. `payload` is a JSON object (or empty); the answer is JSON text (≤ 1 MiB).
    pub async fn invoke(&self, command: &str, payload: &str) -> Result<String, String> {
        let args: Value = if payload.trim().is_empty() { json!({}) } else { serde_json::from_str(payload).map_err(|e| format!("invalid payload: {e}"))? };
        let out = self.route(command, &Args(&args)).await?;
        let text = out.to_string();
        if text.len() > ipc_guard::MAX_IPC_PAYLOAD {
            return Err(format!("answer too large ({} bytes, limit {})", text.len(), ipc_guard::MAX_IPC_PAYLOAD));
        }
        Ok(text)
    }
}

/// Typed access to the payload object (accepts `camelCase` and `snake_case`).
struct Args<'a>(&'a Value);

fn snake(key: &str) -> String {
    let mut out = String::new();
    for c in key.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

impl Args<'_> {
    fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key).or_else(|| self.0.get(snake(key))).filter(|v| !v.is_null())
    }
    fn str(&self, key: &str) -> Result<String, String> {
        self.get(key).and_then(|v| v.as_str()).map(String::from).ok_or_else(|| format!("missing argument `{key}`"))
    }
    fn opt_str(&self, key: &str) -> Option<String> {
        self.get(key).and_then(|v| v.as_str()).map(String::from)
    }
    fn i64(&self, key: &str) -> Result<i64, String> {
        self.get(key).and_then(|v| v.as_i64()).ok_or_else(|| format!("missing argument `{key}`"))
    }
    fn opt_u32(&self, key: &str) -> Option<u32> {
        self.get(key).and_then(|v| v.as_u64()).map(|v| v as u32)
    }
    fn opt_bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(|v| v.as_bool())
    }
    fn bool(&self, key: &str) -> bool {
        self.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
    }
    fn de<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<T, String> {
        serde_json::from_value(self.get(key).cloned().ok_or_else(|| format!("missing argument `{key}`"))?).map_err(|e| format!("invalid argument `{key}`: {e}"))
    }
    fn opt_de<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => serde_json::from_value(v.clone()).map(Some).map_err(|e| format!("invalid argument `{key}`: {e}")),
        }
    }
}

/// What the user reads when a translation fails.
pub fn friendly_translation(err: &TranslateError) -> String {
    match err {
        TranslateError::Empty => "Rien à traduire.".into(),
        TranslateError::TooLong => "Cette phrase est trop longue pour le service de traduction (500 octets au maximum).".into(),
        TranslateError::BadTarget(_) => "Langue de traduction non prise en charge.".into(),
        TranslateError::QuotaExhausted => "Le quota gratuit du service de traduction est épuisé pour aujourd'hui. Utilisez une piste de sous-titres dans une 2ᵉ langue, ou réessayez demain.".into(),
        TranslateError::Network(_) => "Le service de traduction est injoignable pour le moment.".into(),
        TranslateError::Service(_) => "Le service de traduction a répondu de façon inexploitable.".into(),
    }
}

/// What the user reads when the dictionary download fails: never a raw HTTP/technical error.
pub fn friendly(err: DictError) -> String {
    match err {
        DictError::Network(_) | DictError::Manifest(_) => "Le dictionnaire n'est pas téléchargeable pour le moment (serveur injoignable, ou fichier pas encore publié). Vous pouvez réessayer plus tard ou importer votre propre dictionnaire.".into(),
        DictError::Checksum { .. } => "Le fichier téléchargé est corrompu : rien n'a été installé. Réessayez.".into(),
        DictError::Data(_) => "Le fichier de dictionnaire reçu n'est pas valide : rien n'a été installé.".into(),
        DictError::Io(_) => "Impossible d'écrire le dictionnaire : rien n'a été installé.".into(),
    }
}

impl App {
    async fn route(&self, command: &str, a: &Args<'_>) -> Res {
        match command {
            // ---- licence
            "app_status" => self.app_status(),
            "license_activate" => {
                self.activate(a.str("token")?.trim()).await?;
                self.app_status()
            }
            "license_deactivate" => {
                self.deactivate().await?;
                self.app_status()
            }
            "check_license" => Ok(license_json(&self.check_license(&a.str("token")?))),

            // ---- addons
            "addons_list" => self.ok(self.addons.list().await.map_err(e)?),
            "addon_install" | "install_addon" => self.ok(self.addons.install(&a.str("url")?).await.map_err(e)?),
            "addon_remove" => {
                self.addons.remove(&a.str("id")?).await.map_err(e)?;
                Ok(Value::Null)
            }
            "addon_set_enabled" => {
                self.addons.set_enabled(&a.str("id")?, a.bool("enabled")).await.map_err(e)?;
                Ok(Value::Null)
            }

            // ---- catalogue and sources
            "catalog_list" => {
                // the web UI's single catalogue command: trending, or a search when `text` is given
                let text = a.opt_str("text").unwrap_or_default();
                let mut page = if text.trim().is_empty() { self.catalog.trending(a.opt_u32("page").unwrap_or(1)).await.map_err(e)? } else { self.catalog.search(text.trim()).await.map_err(e)? };
                page.items = apply_filter(page.items, &Filter { genre: a.opt_str("genre"), jlpt: a.opt_str("jlpt"), year: a.opt_u32("year") });
                self.ok(page)
            }
            // one catalogue entry by AniList id (cached): the titles the subtitle search needs for a library file
            "catalog_media" => self.ok(self.catalog.by_id(a.i64("id").ok().and_then(|n| u32::try_from(n).ok()).ok_or("id invalide")?).await.map_err(e)?),
            "catalog_trending" => self.ok(self.catalog.trending(a.opt_u32("page").unwrap_or(1)).await.map_err(e)?),
            "catalog_search" => {
                let text = a.opt_str("text").unwrap_or_default();
                let mut page = if text.trim().is_empty() { self.catalog.trending(1).await.map_err(e)? } else { self.catalog.search(text.trim()).await.map_err(e)? };
                page.items = apply_filter(page.items, &Filter { genre: a.opt_str("genre"), jlpt: a.opt_str("jlpt"), year: a.opt_u32("year") });
                self.ok(page)
            }
            "anime_streams" => {
                let id = a.i64("anilistId")?;
                let filter: StreamFilter = a.opt_de("filter")?.unwrap_or_default();
                let (ids, id_mapping) = self.anime_ids(id, a.opt_u32("episode")).await?;
                let agg = self.addons.streams_multi("anime", &ids).await.map_err(e)?;
                let out = apply(&self.gate(), agg.items.clone(), &filter);
                self.ok(json!({ "outcome": out, "failures": agg.failures, "queried": agg.queried, "partial": agg.partial(), "ids": ids, "id_mapping": id_mapping }))
            }
            "anime_subtitles" => {
                let (ids, _) = self.anime_ids(a.i64("anilistId")?, a.opt_u32("episode")).await?;
                self.ok(self.addons.subtitles_multi("anime", &ids).await.map_err(e)?)
            }

            // ---- online subtitle providers: searched only when the user presses the button. The Jimaku key is the user's own;
            // it is stored locally, never returned, and only ever sent to jimaku.cc.
            "subtitle_sources_search" => {
                let titles: TitleNames = a.de("titles")?;
                let id = u32::try_from(a.i64("anilistId")?).map_err(|_| "invalid anilistId".to_string())?;
                let key = self.jimaku_key().await;
                let r = self.subsources.search(id, &titles, a.opt_u32("episode"), key.as_deref()).await;
                let items: Vec<Value> = r.files.iter().map(|f| json!({ "lang": "ja", "url": f.url, "addon_id": f.provider, "name": f.name, "entry": f.entry, "format": f.format, "size": f.size, "episode": f.episode })).collect();
                self.ok(json!({ "items": items, "notes": r.notes }))
            }
            "jimaku_key_status" => self.ok(json!({ "has_key": self.jimaku_key().await.is_some() })),
            "jimaku_key_set" => {
                let key = a.str("key")?;
                let key = key.trim();
                if key.chars().any(|c| c.is_control() || c.is_whitespace()) || key.len() > 200 {
                    return Err("this does not look like an API key".into());
                }
                if key.is_empty() {
                    self.db.delete_setting("jimaku_key").await.map_err(e)?;
                } else {
                    self.db.put_setting("jimaku_key", key).await.map_err(e)?;
                }
                self.ok(json!({ "has_key": !key.is_empty() }))
            }

            // ---- subtitles
            "subtitles_load" => {
                let primary = parse_subtitles(&self.fetch_text(&a.str("url")?).await?);
                match a.opt_str("secondaryUrl") {
                    Some(u2) => {
                        let secondary = parse_subtitles(&self.fetch_text(&u2).await?);
                        self.ok(pair_bilingual(&primary, &secondary))
                    }
                    None => self.ok(pair_bilingual(&primary, &[])),
                }
            }
            // a subtitle file's decoded text (the shell hands it to the native player)
            "subtitle_text" => self.ok(json!({ "text": self.fetch_text(&a.str("url")?).await? })),
            // any subtitle URL → WebVTT for a <track> (ASS keeps text and timing only: `lossy: true`)
            "subtitles_vtt" => self.ok(immersion_core::study::subtitles_to_vtt(&self.fetch_text(&a.str("url")?).await?)),
            // the text of a file the user picked or that sits next to the video, optionally with a second-language file
            "subtitles_parse" => {
                let secondary = a.opt_str("secondaryText").map(|t| parse_subtitles(&t)).unwrap_or_default();
                self.ok(pair_bilingual(&parse_subtitles(&a.str("text")?), &secondary))
            }

            // ---- library (the directory walk is native: the shell lists files, this stores/lists them)
            "library_items" => self.ok(self.library.items(self.active_profile().await).await.map_err(e)?),

            // ---- profiles
            "profiles_list" => {
                let gate = self.gate();
                self.ok(json!({ "profiles": self.profiles.list().await.map_err(e)?, "active": self.active_profile().await,
                                "locked": !gate.is_enabled(Feature::MultipleProfiles) }))
            }
            "profile_create" => {
                let level = a.get("jlptLevel").and_then(|v| v.as_u64()).map(|v| v as u8);
                self.ok(self.profiles.create(&self.gate(), &a.str("name")?, level).await.map_err(e)?)
            }
            "profile_delete" => {
                self.profiles.delete(a.i64("id")?).await.map_err(e)?;
                Ok(Value::Null)
            }
            "profile_select" => {
                self.profiles.set_active(&self.gate(), a.i64("id")?).await.map_err(e)?;
                Ok(Value::Null)
            }

            // ---- flashcards, backup, Anki
            "flashcard_add" => {
                let card: Flashcard = a.de("card")?;
                let p = self.active_profile().await;
                let id = self.flashcards.add(p, &card).await.map_err(e)?;
                self.stats.record_word(p, self.ctx.now()).await.map_err(e)?;
                self.events.emit("word-saved", &json!({ "id": id }));
                Ok(json!(id))
            }
            "flashcards_list" => self.ok(self.flashcards.list(self.active_profile().await).await.map_err(e)?),
            "flashcard_delete" => {
                self.flashcards.delete(self.active_profile().await, a.i64("id")?).await.map_err(e)?;
                Ok(Value::Null)
            }
            "anki_export" => {
                let cards = self.flashcards.list(self.active_profile().await).await.map_err(e)?;
                self.ok(anki::export_csv(&self.gate(), &cards, &a.opt_str("deck").unwrap_or_default()).map_err(e)?)
            }
            "anki_import" => {
                let p = self.active_profile().await;
                let existing = self.flashcards.list(p).await.map_err(e)?;
                let opts = a.opt_de::<anki::ImportOptions>("options")?.unwrap_or(anki::ImportOptions { mapping: None, skip_duplicates: true, has_header: true });
                let rep = anki::import_anki_csv(&self.gate(), &a.str("text")?, &existing, &opts).map_err(e)?;
                for c in &rep.cards {
                    self.flashcards.add(p, c).await.map_err(e)?;
                }
                Ok(json!({ "added": rep.cards.len(), "duplicates_skipped": rep.duplicates_skipped }))
            }
            // FREE (basic feature): the user's own data is never held hostage
            "backup_export" => {
                let cards = self.flashcards.list(self.active_profile().await).await.map_err(e)?;
                let (name, content) = match a.str("format")?.as_str() {
                    "csv" => ("immersion-flashcards.csv", anki::backup_csv(&cards)),
                    "json" => ("immersion-flashcards.json", anki::export_json(&cards)),
                    _ => return Err("format must be csv or json".into()),
                };
                self.ok(json!({ "filename": name, "content": content, "count": cards.len() }))
            }
            "backup_import" => {
                let p = self.active_profile().await;
                let incoming = anki::restore(&a.str("text")?).map_err(e)?;
                let have: std::collections::HashSet<(String, String)> = self.flashcards.list(p).await.map_err(e)?.into_iter().map(|c| (c.word, c.sentence)).collect();
                let (mut added, mut skipped) = (0, 0);
                for c in incoming {
                    if have.contains(&(c.word.clone(), c.sentence.clone())) {
                        skipped += 1;
                    } else {
                        self.flashcards.add(p, &c).await.map_err(e)?;
                        added += 1;
                    }
                }
                Ok(json!({ "added": added, "skipped": skipped }))
            }

            // ---- statistics, goals
            "player_progress" => {
                let (p, now) = (self.active_profile().await, self.ctx.now());
                self.stats.record_watch(p, now, a.opt_u32("seconds").unwrap_or(0).min(600)).await.map_err(e)?;
                if let (true, Some(series), Some(ep)) = (a.bool("episodeDone"), a.opt_str("series"), a.opt_u32("episode")) {
                    self.stats.record_episode(p, now, &series, ep, a.opt_u32("totalEpisodes")).await.map_err(e)?;
                }
                Ok(Value::Null)
            }
            "stats_summary" => {
                let days = a.opt_u32("days").unwrap_or(7);
                self.ok(self.stats.summary(&self.gate(), self.active_profile().await, self.ctx.now(), days).await.map_err(e)?)
            }
            "goals_progress" => {
                let gate = self.gate();
                if !gate.is_enabled(Feature::ImmersionGoals) {
                    return Ok(json!({ "locked": true, "goals": [] }));
                }
                let g = self.goals.progress(&gate, self.active_profile().await, self.ctx.now()).await.map_err(e)?;
                self.ok(json!({ "locked": false, "goals": g }))
            }
            "goal_set" => {
                let goal = Goal { kind: a.de::<GoalKind>("kind")?, period: a.de::<Period>("period")?, target: a.opt_u32("target").ok_or("missing argument `target`")? };
                self.goals.set(&self.gate(), self.active_profile().await, &goal).await.map_err(e)?;
                Ok(Value::Null)
            }
            "goal_clear" => {
                self.goals.clear(&self.gate(), self.active_profile().await, a.de::<GoalKind>("kind")?).await.map_err(e)?;
                Ok(Value::Null)
            }

            // ---- cloud sync (interface only), feature flags
            "sync_status" => self.sync_status().await,
            "sync_configure" => {
                self.cloud.configure(&self.gate(), &a.str("url")?, &a.str("token")?).await.map_err(e)?;
                self.sync_status().await
            }
            "sync_push" => self.ok(self.cloud.push(&self.gate()).map_err(e)?),
            "sync_pull" => self.ok(self.cloud.pull(&self.gate()).map_err(e)?),
            "flags_list" => {
                let env = self.config.env.clone();
                self.ok(flags::snapshot(&self.gate(), &move |k| env(k)))
            }

            // ---- dictionary (basic feature, free) and grammar (Supporter)
            "dict_status" => self.ok(json!({ "installed": dict_install::installed(&*self.dictionary_db).await, "attribution": dict_install::ATTRIBUTION,
                                             "manifest_url": self.config.dict_manifest_url })),
            "dict_check" => {
                let m = dict_install::fetch_manifest(&*self.http, &self.config.dict_manifest_url).await.map_err(friendly)?;
                let update = dict_install::installed(&*self.dictionary_db).await.is_some_and(|i| dict_install::update_available(&i, &m));
                self.ok(json!({ "manifest": m, "update_available": update }))
            }
            "dict_install" => {
                let m = dict_install::fetch_manifest(&*self.http, &self.config.dict_manifest_url).await.map_err(friendly)?;
                self.ok(dict_install::install_into(&*self.http, &m, &*self.dictionary_db).await.map_err(friendly)?)
            }
            // a jmdict-simplified JSON document given directly by the host (tests, custom dictionaries)
            "load_dictionary" => {
                let text = a.str("json")?;
                let info = dict_install::import_jmdict(text.as_bytes(), &*self.dictionary_db, &a.opt_str("version").unwrap_or_else(|| "personnalisé".into()), "—").await.map_err(friendly)?;
                self.ok(info)
            }
            "dict_langs_get" => {
                let installed = dict_install::installed(&*self.dictionary_db).await;
                // an installation from before several languages were kept holds English only
                let available = installed.map(|i| if i.languages.is_empty() { vec!["eng".to_string()] } else { i.languages }).unwrap_or_default();
                self.ok(json!({ "selected": self.dict_langs().await, "available": available, "max": dictionary::MAX_LANGS }))
            }
            "dict_langs_set" => {
                let langs: Vec<String> = a.de("langs")?;
                let langs = dictionary::normalize_langs(&langs)?;
                self.profiles.set_pref(self.active_profile().await, "dict_langs", &langs.join(",")).await.map_err(e)?;
                self.ok(json!({ "selected": langs }))
            }
            // ---- translation overlay (a basic feature). Machine translation sends the sentence to a third party: it needs the
            // user's explicit opt-in, recorded per profile, and is refused without it.
            "translate_prefs_get" => self.translate_prefs().await,
            "translate_prefs_set" => {
                let profile = self.active_profile().await;
                let flag = |b: bool| if b { "1" } else { "0" };
                if let Some(v) = a.opt_bool("overlay") {
                    self.profiles.set_pref(profile, "overlay", flag(v)).await.map_err(e)?;
                }
                if let Some(t) = a.opt_str("target") {
                    let t = translate::normalize_target(&t).map_err(|x| friendly_translation(&x))?;
                    self.profiles.set_pref(profile, "translate_target", &t).await.map_err(e)?;
                }
                if let Some(v) = a.opt_bool("machine") {
                    self.profiles.set_pref(profile, "machine_consent", flag(v)).await.map_err(e)?;
                    if !v {
                        self.profiles.set_pref(profile, "machine_auto", "0").await.map_err(e)?;
                    }
                }
                if let Some(v) = a.opt_bool("auto") {
                    if v && !self.machine_consented().await {
                        return Err("accept the translation service's conditions first".into());
                    }
                    self.profiles.set_pref(profile, "machine_auto", flag(v)).await.map_err(e)?;
                }
                self.translate_prefs().await
            }
            "translate_sentence" => {
                if !self.machine_consented().await {
                    return Err("machine translation is off: turn it on (and accept that the sentence is sent to the service) first".into());
                }
                let target = self.pref_or("translate_target", "fr").await;
                let t = self.translator.translate(&a.str("text")?, &target).await.map_err(|x| friendly_translation(&x))?;
                self.ok(t)
            }
            "dictionary_lookup" => match self.dictionary().await? {
                None => Ok(json!({ "installed": false, "entry": null })),
                // an installation from an older version: its data has no pitch accent and one entry per word
                Some(d) if !d.is_current() => Ok(json!({ "installed": true, "outdated": true, "entry": null, "entries": [] })),
                Some(d) => {
                    let text = a.str("text")?;
                    let idx = a.opt_u32("charIdx").unwrap_or(0) as usize;
                    // `start`/`end` pick one of the alternatives the previous answer offered
                    let span = match (a.opt_u32("start"), a.opt_u32("end")) {
                        (Some(s), Some(en)) if s < en => Some((s as usize, en as usize)),
                        _ => None,
                    };
                    let l = d.lookup(&text, idx, span).await.map_err(e)?;
                    let entry = match (&l.token, l.entries.first()) {
                        (Some(t), Some(first)) => Some(dictionary::legacy(first, &t.surface)),
                        _ => None,
                    };
                    self.ok(json!({ "installed": true, "outdated": false, "token": l.token, "entries": l.entries, "alternatives": l.alternatives, "entry": entry }))
                }
            },
            "sentence_analysis" => {
                // locked users get the lock before anything else, even without a dictionary
                if !self.gate().is_enabled(Feature::GrammarAnalysis) {
                    return Err(format!("supporter_feature:{}", Feature::GrammarAnalysis.key()));
                }
                let Some(dict) = self.dictionary().await? else { return Err("no dictionary installed".into()) };
                self.ok(grammar::analyze(&self.gate(), &dict, &a.str("text")?, a.opt_u32("charIdx").unwrap_or(0) as usize).await.map_err(e)?)
            }

            other => Err(format!("unknown command `{other}`")),
        }
    }

    fn app_status(&self) -> Res {
        let gate = self.gate();
        let features: Vec<Value> = Feature::ALL.iter().map(|f| json!({ "key": f.key(), "enabled": gate.is_enabled(*f) })).collect();
        let lic = license_json(gate.status());
        self.ok(json!({
            "license": lic,
            "features": features,
            "core_features": CORE_FEATURES,
            "support_notice": { "fr": SUPPORT_NOTICE_FR, "en": SUPPORT_NOTICE_EN },
            "machine_hash": self.machine_hash,
            "dev_keys": self.config.dev_keys,
        }))
    }

    async fn sync_status(&self) -> Res {
        let gate = self.gate();
        self.ok(json!({ "status": self.cloud.status(&gate), "config": self.cloud.config().await.map_err(e)?,
                        "locked": !gate.is_enabled(Feature::CloudSync) }))
    }

    /// The identifiers to ask addons about for an AniList title (see [`idmap`]) and how the mapping went:
    /// `"ok"`, `"unknown"` (no counterpart) or `"unavailable: <why>"`. A failed mapping never fails the request.
    async fn anime_ids(&self, anilist_id: i64, episode: Option<u32>) -> Result<(Vec<String>, String), String> {
        let anilist_id = u32::try_from(anilist_id).map_err(|_| "invalid anilistId".to_string())?;
        let (kitsu, status) = match self.idmap.kitsu_id(anilist_id).await {
            Mapping::Kitsu(k) => (Some(k), "ok".to_string()),
            Mapping::Unknown => (None, "unknown".to_string()),
            Mapping::Unavailable(why) => (None, format!("unavailable: {why}")),
        };
        Ok((idmap::addon_ids(anilist_id, kitsu.as_deref(), episode), status))
    }

    /// Downloads a subtitle file **from the URL an addon gave us**.
    async fn fetch_text(&self, url: &str) -> Result<String, String> {
        let u = url::Url::parse(url).map_err(e)?;
        if !matches!(u.scheme(), "http" | "https") {
            return Err("only http(s) subtitle URLs are allowed".into());
        }
        let mut opts = HttpOptions::default().timeout(15_000).max_bytes(2 * 1024 * 1024);
        // the user's Jimaku key goes to Jimaku and nowhere else (its download links may need it)
        if self.subsources.jimaku_host().is_some_and(|h| u.host_str() == Some(h.as_str())) {
            if let Some(key) = self.jimaku_key().await {
                opts = opts.header("Authorization", &key);
            }
        }
        let resp = self.http.get(u.as_str(), &opts).await.map_err(e)?;
        if !resp.is_success() {
            return Err(format!("the subtitle server answered HTTP {}", resp.status));
        }
        Ok(decode_bytes(&resp.body))
    }
}

/// `{ state, plan, expires_at, error }` as the UI expects it.
fn license_json(status: &LicenseStatus) -> Value {
    let (state, plan, expires, error) = match status {
        LicenseStatus::None => ("none", None, None, None),
        LicenseStatus::Active(l) => ("active", Some(format!("{:?}", l.plan)), l.expires_at, None),
        LicenseStatus::Expired(l) => ("expired", Some(format!("{:?}", l.plan)), l.expires_at, None),
        LicenseStatus::Invalid(err) => ("invalid", None, None, Some(err.to_string())),
    };
    json!({ "state": state, "plan": plan, "expires_at": expires, "error": error })
}
