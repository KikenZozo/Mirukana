//! Per-addon health and exponential backoff.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::Arc;
use std::time::Duration;

use immersion_platform::Clock;

use serde::Serialize;

/// Exponential backoff parameters: `base * 2^(failures-1)`, capped at `max`.
#[derive(Debug, Clone, Copy)]
pub struct Backoff {
    pub base: Duration,
    pub max: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self { base: Duration::from_secs(2), max: Duration::from_secs(300) }
    }
}

impl Backoff {
    pub fn delay(&self, consecutive_failures: u32) -> Duration {
        if consecutive_failures == 0 {
            return Duration::ZERO;
        }
        let exp = (consecutive_failures - 1).min(20);
        self.base.saturating_mul(2u32.saturating_pow(exp)).min(self.max)
    }
}

#[derive(Debug, Clone, Default)]
struct Entry {
    consecutive_failures: u32,
    last_error: Option<String>,
    /// Monotonic milliseconds ([`Clock::now_millis`]).
    retry_at: Option<u64>,
    ever_ok: bool,
}

/// What the "Addons" screen shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HealthSnapshot {
    pub consecutive_failures: u32,
    pub last_error: Option<String>,
    pub ever_ok: bool,
    pub backing_off_for_secs: u64,
}

/// Thread-safe health book-keeping for every addon.
pub struct HealthTracker {
    backoff: Backoff,
    clock: Arc<dyn Clock>,
    entries: Mutex<HashMap<String, Entry>>,
}

impl HealthTracker {
    pub fn new(backoff: Backoff, clock: Arc<dyn Clock>) -> Self {
        Self { backoff, clock, entries: Mutex::new(HashMap::new()) }
    }

    pub fn with_default_backoff(clock: Arc<dyn Clock>) -> Self {
        Self::new(Backoff::default(), clock)
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    pub fn record_success(&self, addon_id: &str) {
        let mut g = self.entries.lock().expect("health lock");
        let e = g.entry(addon_id.to_string()).or_default();
        e.consecutive_failures = 0;
        e.retry_at = None;
        e.last_error = None;
        e.ever_ok = true;
    }

    pub fn record_failure(&self, addon_id: &str, error: &str) {
        self.record_failure_at(addon_id, error, self.clock.now_millis());
    }

    pub fn record_failure_at(&self, addon_id: &str, error: &str, now_ms: u64) {
        let mut g = self.entries.lock().expect("health lock");
        let e = g.entry(addon_id.to_string()).or_default();
        e.consecutive_failures = e.consecutive_failures.saturating_add(1);
        e.last_error = Some(error.to_string());
        e.retry_at = Some(now_ms + self.backoff.delay(e.consecutive_failures).as_millis() as u64);
    }

    pub fn is_backing_off(&self, addon_id: &str) -> bool {
        self.is_backing_off_at(addon_id, self.clock.now_millis())
    }

    pub fn is_backing_off_at(&self, addon_id: &str, now_ms: u64) -> bool {
        let g = self.entries.lock().expect("health lock");
        g.get(addon_id).and_then(|e| e.retry_at).is_some_and(|t| now_ms < t)
    }

    pub fn snapshot(&self, addon_id: &str) -> Option<HealthSnapshot> {
        self.snapshot_at(addon_id, self.clock.now_millis())
    }

    pub fn snapshot_at(&self, addon_id: &str, now_ms: u64) -> Option<HealthSnapshot> {
        let g = self.entries.lock().expect("health lock");
        g.get(addon_id).map(|e| HealthSnapshot {
            consecutive_failures: e.consecutive_failures,
            last_error: e.last_error.clone(),
            ever_ok: e.ever_ok,
            backing_off_for_secs: e.retry_at.map(|t| t.saturating_sub(now_ms) / 1000).unwrap_or(0),
        })
    }

    /// Forgets an addon (when it is removed).
    pub fn forget(&self, addon_id: &str) {
        self.entries.lock().expect("health lock").remove(addon_id);
    }
}
