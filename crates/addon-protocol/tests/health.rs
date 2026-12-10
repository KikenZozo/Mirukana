use std::sync::Arc;
use std::time::Duration;

use addon_protocol::{Backoff, HealthTracker};

#[test]
fn backoff_doubles_then_caps() {
    let b = Backoff { base: Duration::from_secs(2), max: Duration::from_secs(30) };
    assert_eq!(b.delay(0), Duration::ZERO);
    assert_eq!(b.delay(1), Duration::from_secs(2));
    assert_eq!(b.delay(2), Duration::from_secs(4));
    assert_eq!(b.delay(3), Duration::from_secs(8));
    assert_eq!(b.delay(4), Duration::from_secs(16));
    assert_eq!(b.delay(5), Duration::from_secs(30));
    assert_eq!(b.delay(60), Duration::from_secs(30));
}

#[test]
fn failures_back_off_and_success_resets() {
    let t = HealthTracker::new(Backoff { base: Duration::from_secs(2), max: Duration::from_secs(60) }, Arc::new(immersion_platform::SystemClock));
    let t0: u64 = 1_000_000;
    assert!(!t.is_backing_off_at("a", t0));

    t.record_failure_at("a", "boom", t0);
    assert!(t.is_backing_off_at("a", t0 + 1_000));
    assert!(!t.is_backing_off_at("a", t0 + 3_000));

    t.record_failure_at("a", "boom again", t0 + 3_000);
    let snap = t.snapshot_at("a", t0 + 3_000).unwrap();
    assert_eq!(snap.consecutive_failures, 2);
    assert_eq!(snap.last_error.as_deref(), Some("boom again"));
    assert_eq!(snap.backing_off_for_secs, 4);

    t.record_success("a");
    let snap = t.snapshot("a").unwrap();
    assert_eq!(snap.consecutive_failures, 0);
    assert!(snap.ever_ok);
    assert!(!t.is_backing_off("a"));
}

#[test]
fn forgotten_addons_have_no_state() {
    let t = HealthTracker::with_default_backoff(Arc::new(immersion_platform::SystemClock));
    t.record_failure("a", "x");
    t.forget("a");
    assert!(t.snapshot("a").is_none());
}
