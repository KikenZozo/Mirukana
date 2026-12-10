//! CA4 / CA5 / CA6 at application level: start-up with the network cut.

use immersion_native::{boot, license_path};
use licensing::{issue, machine_hash, Feature, KeyPair, LicensePayload, LicenseStatus, LicenseStore, Plan, CORE_FEATURES};

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;

fn keys() -> KeyPair {
    KeyPair::from_secret_bytes([42u8; 32])
}

fn payload(plan: Plan, expires_at: Option<i64>, machines: Vec<String>) -> LicensePayload {
    LicensePayload { v: 1, license_id: "L-1".into(), plan, issued_at: NOW - DAY, expires_at, machine_ids: machines }
}

/// Seeds an encrypted licence file exactly as the application would store it.
fn store_token(dir: &std::path::Path, install_id: &str, token: &str) {
    LicenseStore::new(license_path(dir), install_id).save(token).unwrap();
}

#[tokio::test]
async fn ca4_ca6_offline_start_without_licence_keeps_every_core_feature() {
    let dir = tempfile::tempdir().unwrap();
    // plain #[test]: no async runtime and no HTTP client exist in this test at all
    let app = boot(dir.path(), keys().public_bytes(), NOW).await.unwrap();
    assert_eq!(app.license_status(), LicenseStatus::None);
    let gate = app.gate();
    for f in CORE_FEATURES {
        assert!(gate.core_available(f));
    }
    for f in Feature::ALL {
        assert!(!gate.is_enabled(f));
    }
    assert!(app.addons.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn ca6_offline_start_with_a_valid_licence_unlocks_advanced_features() {
    let dir = tempfile::tempdir().unwrap();
    let kp = keys();
    // first boot creates the install id; the licence is then bound to this installation
    let first = boot(dir.path(), kp.public_bytes(), NOW).await.unwrap();
    let install_id = immersion_core::store::install_id(&*first.db, "x").await.unwrap();
    let token = issue(&kp, &payload(Plan::SupporterLifetime, None, vec![machine_hash(&install_id)]));
    store_token(dir.path(), &install_id, &token);
    drop(first);

    let app = boot(dir.path(), kp.public_bytes(), NOW).await.unwrap();
    assert!(app.license_status().is_active());
    for f in Feature::ALL {
        assert!(app.gate().is_enabled(f), "{}", f.key());
    }
    for f in CORE_FEATURES {
        assert!(app.gate().core_available(f));
    }
}

#[tokio::test]
async fn ca5_an_expired_monthly_licence_at_start_up_turns_advanced_features_off_only() {
    let dir = tempfile::tempdir().unwrap();
    let kp = keys();
    let first = boot(dir.path(), kp.public_bytes(), NOW).await.unwrap();
    let install_id = immersion_core::store::install_id(&*first.db, "x").await.unwrap();
    drop(first);
    let token = issue(&kp, &payload(Plan::SupporterMonthly, Some(NOW - 30 * DAY), vec![]));
    store_token(dir.path(), &install_id, &token);

    let app = boot(dir.path(), kp.public_bytes(), NOW).await.unwrap();
    assert!(matches!(app.license_status(), LicenseStatus::Expired(_)));
    for f in Feature::ALL {
        assert!(!app.gate().is_enabled(f));
    }
    for f in CORE_FEATURES {
        assert!(app.gate().core_available(f));
    }
}

#[tokio::test]
async fn a_corrupted_or_foreign_licence_file_never_prevents_start_up() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(license_path(dir.path()), b"this is not a licence").unwrap();
    let app = boot(dir.path(), keys().public_bytes(), NOW).await.unwrap();
    assert_eq!(app.license_status(), LicenseStatus::None);
    for f in CORE_FEATURES {
        assert!(app.gate().core_available(f));
    }
}

#[tokio::test]
async fn activating_and_deactivating_a_key_works_offline() {
    let dir = tempfile::tempdir().unwrap();
    let kp = keys();
    let app = boot(dir.path(), kp.public_bytes(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64).await.unwrap();
    let token = issue(&kp, &LicensePayload { v: 1, license_id: "L-2".into(), plan: Plan::SupporterLifetime, issued_at: 0, expires_at: None, machine_ids: vec![] });
    assert!(app.activate("garbage").await.is_err());
    assert!(app.activate(&token).await.unwrap() != LicenseStatus::None);
    assert!(app.gate().is_enabled(Feature::AnkiExport));

    // survives a restart (encrypted file)
    drop(app);
    let app = boot(dir.path(), kp.public_bytes(), NOW).await.unwrap();
    assert!(app.gate().is_enabled(Feature::AnkiExport));

    app.deactivate().await.unwrap();
    assert!(!app.gate().is_enabled(Feature::AnkiExport));
    assert!(app.gate().core_available("playback"));
}
