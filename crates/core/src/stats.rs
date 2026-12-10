//! Immersion statistics, aggregated per day and per profile.
//!
//! *Collecting* is always on and local (it is the user's own data). What the Supporter feature
//! [`Feature::ImmersionStats`] unlocks is the *detailed view*: the time graph and the per-series
//! progress. Without a licence the raw totals are still shown (a preview).

use immersion_platform::{id_key, Json};
use serde_json::json;
use licensing::{Feature, FeatureGate};
use serde::Serialize;

use crate::store::{Ctx, SEP};
use crate::error::{FeatureError, FeatureResult};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Totals {
    pub seconds_watched: i64,
    pub words_saved: i64,
    pub episodes_watched: i64,
    pub series_started: i64,
    pub series_completed: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DayStat {
    pub date: String,
    pub seconds_watched: i64,
    pub words_saved: i64,
    pub episodes_watched: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SeriesProgress {
    pub series: String,
    pub episodes_seen: i64,
    pub total_episodes: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Detailed {
    pub days: Vec<DayStat>,
    pub in_progress: Vec<SeriesProgress>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsSummary {
    pub totals: Totals,
    /// `None` when the feature is locked.
    pub detailed: Option<Detailed>,
    pub locked: bool,
}

/// Civil date (year, month, day) of a day number counted from 1970-01-01.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Inverse of [`civil_from_days`].
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = i64::from(if m > 2 { m - 3 } else { m + 9 });
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `YYYY-MM-DD` (UTC) of a Unix timestamp.
pub fn date_of(unix_secs: i64) -> String {
    let (y, m, d) = civil_from_days(unix_secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

pub struct Stats {
    ctx: Ctx,
}

const COLUMNS: [&str; 5] = ["seconds_watched", "words_saved", "episodes_watched", "series_started", "series_completed"];

impl Stats {
    pub fn new(ctx: Ctx) -> Self {
        Self { ctx }
    }

    async fn bump(&self, profile: i64, now: i64, column: &str, by: i64) -> FeatureResult<()> {
        debug_assert!(COLUMNS.contains(&column));
        let key = format!("{}:{}", id_key(profile), date_of(now));
        let mut doc = self.ctx.db.get("stats_daily", &key).await?.unwrap_or_else(|| json!({}));
        doc[column] = json!(doc[column].as_i64().unwrap_or(0) + by);
        self.ctx.db.put("stats_daily", &key, &doc).await?;
        Ok(())
    }

    /// Player progress event (every 30 s, and on pause/stop): `seconds` actually watched since the
    /// previous event.
    pub async fn record_watch(&self, profile: i64, now: i64, seconds: u32) -> FeatureResult<()> {
        self.bump(profile, now, "seconds_watched", i64::from(seconds)).await
    }

    /// Dictionary event: a word was saved.
    pub async fn record_word(&self, profile: i64, now: i64) -> FeatureResult<()> {
        self.bump(profile, now, "words_saved", 1).await
    }

    /// An episode was watched. Counted once per (profile, series, episode).
    pub async fn record_episode(&self, profile: i64, now: i64, series: &str, episode: u32, total: Option<u32>) -> FeatureResult<()> {
        let db = &self.ctx.db;
        let p = id_key(profile);
        let seen_key = format!("{p}:{series}{SEP}{episode:06}");
        let is_new = db.get("episodes_seen", &seen_key).await?.is_none();
        if is_new {
            db.put("episodes_seen", &seen_key, &json!(1)).await?;
        }
        let prog_key = format!("{p}:{series}");
        let mut prog: Json = match db.get("series_progress", &prog_key).await? {
            Some(d) => d,
            None => json!({ "total_episodes": null, "started_at": now, "completed": false, "__new": true }),
        };
        let started = prog.get("__new").is_some();
        if let Some(t) = total {
            prog["total_episodes"] = json!(t);
        }
        let seen = db.list("episodes_seen", &format!("{p}:{series}{SEP}")).await?.len() as i64;
        let completed = !prog["completed"].as_bool().unwrap_or(false) && prog["total_episodes"].as_i64().is_some_and(|t| t <= seen);
        if completed {
            prog["completed"] = json!(true);
        }
        if let Some(o) = prog.as_object_mut() {
            o.remove("__new");
        }
        db.put("series_progress", &prog_key, &prog).await?;
        if is_new {
            self.bump(profile, now, "episodes_watched", 1).await?;
        }
        if started {
            self.bump(profile, now, "series_started", 1).await?;
        }
        if completed {
            self.bump(profile, now, "series_completed", 1).await?;
        }
        Ok(())
    }

    pub(crate) async fn daily_rows(&self, profile: i64) -> FeatureResult<Vec<(String, Json)>> {
        let prefix = format!("{}:", id_key(profile));
        Ok(self.ctx.db.list("stats_daily", &prefix).await?.into_iter().map(|(k, d)| (k[prefix.len()..].to_string(), d)).collect())
    }

    pub async fn totals(&self, profile: i64) -> FeatureResult<Totals> {
        let mut t = Totals::default();
        for (_, d) in self.daily_rows(profile).await? {
            t.seconds_watched += d["seconds_watched"].as_i64().unwrap_or(0);
            t.words_saved += d["words_saved"].as_i64().unwrap_or(0);
            t.episodes_watched += d["episodes_watched"].as_i64().unwrap_or(0);
            t.series_started += d["series_started"].as_i64().unwrap_or(0);
            t.series_completed += d["series_completed"].as_i64().unwrap_or(0);
        }
        Ok(t)
    }

    /// `days` must be 7, 30 or 90. The detailed part is returned only with the feature unlocked.
    pub async fn summary(&self, gate: &FeatureGate, profile: i64, now: i64, days: u32) -> FeatureResult<StatsSummary> {
        if ![7, 30, 90].contains(&days) {
            return Err(FeatureError::Invalid("days must be 7, 30 or 90".into()));
        }
        let totals = self.totals(profile).await?;
        if !gate.is_enabled(Feature::ImmersionStats) {
            return Ok(StatsSummary { totals, detailed: None, locked: true });
        }
        let rows = self.daily_rows(profile).await?;
        let mut out = Vec::new();
        for back in (0..i64::from(days)).rev() {
            let date = date_of(now - back * 86_400);
            let d = rows.iter().find(|(k, _)| *k == date).map(|(_, d)| d);
            let g = |c: &str| d.map(|d| d[c].as_i64().unwrap_or(0)).unwrap_or(0);
            out.push(DayStat { date, seconds_watched: g("seconds_watched"), words_saved: g("words_saved"), episodes_watched: g("episodes_watched") });
        }
        let prefix = format!("{}:", id_key(profile));
        let mut progress: Vec<(i64, SeriesProgress)> = Vec::new();
        for (k, d) in self.ctx.db.list("series_progress", &prefix).await? {
            if d["completed"].as_bool().unwrap_or(false) {
                continue;
            }
            let series = k[prefix.len()..].to_string();
            let seen = self.ctx.db.list("episodes_seen", &format!("{prefix}{series}{SEP}")).await?.len() as i64;
            progress.push((d["started_at"].as_i64().unwrap_or(0), SeriesProgress { series, episodes_seen: seen, total_episodes: d["total_episodes"].as_i64() }));
        }
        progress.sort_by_key(|p| std::cmp::Reverse(p.0));
        let in_progress = progress.into_iter().map(|(_, p)| p).collect();
        Ok(StatsSummary { totals, detailed: Some(Detailed { days: out, in_progress }), locked: false })
    }
}
