//! Immersion goals and progress. Supporter feature [`Feature::ImmersionGoals`]; raw statistics stay free.
//!
//! One goal per kind per profile. Periods are calendar periods in UTC: today, ISO week
//! (Monday–Sunday), calendar month. No badges, no rankings: progress, a projection and a streak.

use immersion_platform::id_key;
use serde_json::json;
use licensing::{Feature, FeatureGate};
use serde::{Deserialize, Serialize};

use crate::store::Ctx;
use crate::error::{FeatureError, FeatureResult};
use crate::stats::{civil_from_days, date_of, days_from_civil, Stats};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalKind {
    MinutesWatched,
    EpisodesWatched,
    WordsSaved,
}

impl GoalKind {
    pub const ALL: [GoalKind; 3] = [GoalKind::MinutesWatched, GoalKind::EpisodesWatched, GoalKind::WordsSaved];
    fn key(self) -> &'static str {
        match self {
            GoalKind::MinutesWatched => "minutes_watched",
            GoalKind::EpisodesWatched => "episodes_watched",
            GoalKind::WordsSaved => "words_saved",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == s)
    }
    fn column(self) -> &'static str {
        match self {
            GoalKind::MinutesWatched => "seconds_watched",
            GoalKind::EpisodesWatched => "episodes_watched",
            GoalKind::WordsSaved => "words_saved",
        }
    }
    fn unit(self) -> &'static str {
        match self {
            GoalKind::MinutesWatched => "minutes",
            GoalKind::EpisodesWatched => "épisodes",
            GoalKind::WordsSaved => "mots",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Daily,
    Weekly,
    Monthly,
}

impl Period {
    fn key(self) -> &'static str {
        match self {
            Period::Daily => "daily",
            Period::Weekly => "weekly",
            Period::Monthly => "monthly",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        [Period::Daily, Period::Weekly, Period::Monthly].into_iter().find(|p| p.key() == s)
    }

    /// First and last day number (days since 1970-01-01) of the period containing `day`.
    fn bounds(self, day: i64) -> (i64, i64) {
        match self {
            Period::Daily => (day, day),
            Period::Weekly => {
                // 1970-01-01 was a Thursday: (day + 3) % 7 == 0 for Mondays
                let monday = day - (day + 3).rem_euclid(7);
                (monday, monday + 6)
            }
            Period::Monthly => {
                let (y, m, _) = civil_from_days(day);
                let first = days_from_civil(y, m, 1);
                let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
                (first, days_from_civil(ny, nm, 1) - 1)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Goal {
    pub kind: GoalKind,
    pub period: Period,
    pub target: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Projection {
    Achieved,
    /// At the current pace the goal is reached on `date`.
    OnTrack { date: String },
    /// At the current pace the period ends `missing` units short.
    Behind { missing: u32 },
    /// Nothing done yet in this period.
    NotStarted,
}

#[derive(Debug, Clone, Serialize)]
pub struct GoalProgress {
    pub goal: Goal,
    pub unit: &'static str,
    pub current: u32,
    /// 0.0–1.0 (capped).
    pub fraction: f64,
    pub projection: Projection,
    /// Consecutive finished periods (plus the current one if already achieved) where the goal was met.
    pub streak: u32,
    /// Gentle in-app message, if any.
    pub notice: Option<String>,
}

pub struct Goals {
    ctx: Ctx,
    stats: Stats,
}

impl Goals {
    pub fn new(ctx: Ctx) -> Self {
        Self { stats: Stats::new(ctx.clone()), ctx }
    }

    pub async fn list(&self, profile: i64) -> FeatureResult<Vec<Goal>> {
        let rows = self.ctx.db.list("goals", &format!("{}:", id_key(profile))).await?;
        let mut goals: Vec<Goal> = rows
            .iter()
            .filter_map(|(_, d)| Some(Goal { kind: GoalKind::parse(d["kind"].as_str()?)?, period: Period::parse(d["period"].as_str()?)?, target: d["target"].as_u64()? as u32 }))
            .collect();
        goals.sort_by_key(|g| g.kind.key());
        Ok(goals)
    }

    /// Replaces the goal of this kind (one per kind per profile).
    pub async fn set(&self, gate: &FeatureGate, profile: i64, goal: &Goal) -> FeatureResult<()> {
        if !gate.is_enabled(Feature::ImmersionGoals) {
            return Err(FeatureError::Locked(Feature::ImmersionGoals.key()));
        }
        if goal.target == 0 || goal.target > 100_000 {
            return Err(FeatureError::Invalid("the target must be between 1 and 100000".into()));
        }
        let doc = json!({ "kind": goal.kind.key(), "period": goal.period.key(), "target": goal.target });
        self.ctx.db.put("goals", &format!("{}:{}", id_key(profile), goal.kind.key()), &doc).await?;
        Ok(())
    }

    pub async fn clear(&self, gate: &FeatureGate, profile: i64, kind: GoalKind) -> FeatureResult<()> {
        if !gate.is_enabled(Feature::ImmersionGoals) {
            return Err(FeatureError::Locked(Feature::ImmersionGoals.key()));
        }
        self.ctx.db.delete("goals", &format!("{}:{}", id_key(profile), kind.key())).await?;
        Ok(())
    }

    /// Sum of the goal's column over the days `from..=to` (day numbers), from rows loaded once.
    fn amount(rows: &[(String, serde_json::Value)], kind: GoalKind, from: i64, to: i64) -> u32 {
        let (from, to) = (date_of_day(from), date_of_day(to));
        let v: i64 = rows.iter().filter(|(d, _)| *d >= from && *d <= to).map(|(_, doc)| doc[kind.column()].as_i64().unwrap_or(0)).sum();
        if kind == GoalKind::MinutesWatched {
            (v / 60) as u32
        } else {
            v as u32
        }
    }

    pub async fn progress(&self, gate: &FeatureGate, profile: i64, now: i64) -> FeatureResult<Vec<GoalProgress>> {
        if !gate.is_enabled(Feature::ImmersionGoals) {
            return Err(FeatureError::Locked(Feature::ImmersionGoals.key()));
        }
        let today = now.div_euclid(86_400);
        let rows = self.stats.daily_rows(profile).await?;
        let mut out = Vec::new();
        for goal in self.list(profile).await? {
            let (start, end) = goal.period.bounds(today);
            let current = Self::amount(&rows, goal.kind, start, today);
            let fraction = (f64::from(current) / f64::from(goal.target)).min(1.0);
            let achieved = current >= goal.target;
            let elapsed = (today - start + 1) as f64;
            let total = (end - start + 1) as f64;

            let projection = if achieved {
                Projection::Achieved
            } else if current == 0 {
                Projection::NotStarted
            } else if goal.period == Period::Daily {
                Projection::Behind { missing: goal.target - current }
            } else {
                let pace = f64::from(current) / elapsed;
                let days_needed = (f64::from(goal.target) / pace).ceil();
                if days_needed <= total {
                    Projection::OnTrack { date: date_of_day(start + days_needed as i64 - 1) }
                } else {
                    let projected = (pace * total).floor() as u32;
                    Projection::Behind { missing: goal.target.saturating_sub(projected) }
                }
            };

            // streak: finished periods backwards, plus the current one if achieved
            let mut streak = u32::from(achieved);
            let mut probe = start - 1;
            for _ in 0..400 {
                let (s, e) = goal.period.bounds(probe);
                if Self::amount(&rows, goal.kind, s, e) >= goal.target {
                    streak += 1;
                    probe = s - 1;
                } else {
                    break;
                }
            }

            let notice = if achieved {
                Some(format!("Objectif atteint : {} {} sur {}.", current, goal.kind.unit(), goal.target))
            } else if elapsed / total >= 0.8 && f64::from(current) / f64::from(goal.target) >= 0.5 {
                Some(format!("Plus que {} {} pour atteindre votre objectif.", goal.target - current, goal.kind.unit()))
            } else {
                None
            };
            out.push(GoalProgress { unit: goal.kind.unit(), goal, current, fraction, projection, streak, notice });
        }
        Ok(out)
    }
}

fn date_of_day(day: i64) -> String {
    date_of(day * 86_400)
}
