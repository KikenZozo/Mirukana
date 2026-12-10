use licensing::*;

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;

fn payload(plan: Plan, expires_at: Option<i64>, machines: Vec<String>) -> LicensePayload {
    LicensePayload { v: 1, license_id: "L-test".into(), plan, issued_at: NOW - 10 * DAY, expires_at, machine_ids: machines }
}

fn keys() -> KeyPair {
    KeyPair::from_secret_bytes([7u8; 32])
}

#[test]
fn issued_keys_verify_with_the_public_key_only() {
    let kp = keys();
    let token = issue(&kp, &payload(Plan::SupporterLifetime, None, vec![]));
    let lic = verify(&kp.public_bytes(), &token, None).unwrap();
    assert_eq!(lic.plan, Plan::SupporterLifetime);
}

#[test]
fn tampering_and_wrong_keys_are_detected() {
    let kp = keys();
    let token = issue(&kp, &payload(Plan::SupporterMonthly, Some(NOW + DAY), vec![]));

    // wrong public key
    let other = KeyPair::from_secret_bytes([9u8; 32]);
    assert_eq!(verify(&other.public_bytes(), &token, None), Err(LicenseError::BadSignature));

    // modified payload (swap in a lifetime licence) keeping the old signature
    let forged = issue(&kp, &payload(Plan::SupporterLifetime, None, vec![]));
    let sig_of_monthly = token.rsplit('.').next().unwrap();
    let mut parts: Vec<&str> = forged.split('.').collect();
    parts[2] = sig_of_monthly;
    assert_eq!(verify(&kp.public_bytes(), &parts.join("."), None), Err(LicenseError::BadSignature));

    // garbage
    for bad in ["", "hello", "IMS1.a.b", "IMS1.a.b.c", "XXX1.aaaa.bbbb"] {
        assert_eq!(verify(&kp.public_bytes(), bad, None), Err(LicenseError::Malformed), "{bad}");
    }
}

#[test]
fn status_none_active_expired_invalid() {
    let kp = keys();
    let pk = kp.public_bytes();
    assert_eq!(evaluate(&pk, None, NOW, None), LicenseStatus::None);

    let lifetime = issue(&kp, &payload(Plan::SupporterLifetime, None, vec![]));
    assert!(evaluate(&pk, Some(&lifetime), NOW + 100 * 365 * DAY, None).is_active());

    let monthly = issue(&kp, &payload(Plan::SupporterMonthly, Some(NOW + DAY), vec![]));
    assert!(evaluate(&pk, Some(&monthly), NOW, None).is_active());
    // 2 days after expiry: still inside the 3-day offline grace period
    assert!(evaluate(&pk, Some(&monthly), NOW + 3 * DAY, None).is_active());
    // well past expiry + grace
    assert!(matches!(evaluate(&pk, Some(&monthly), NOW + 10 * DAY, None), LicenseStatus::Expired(_)));

    assert!(matches!(evaluate(&pk, Some("garbage"), NOW, None), LicenseStatus::Invalid(LicenseError::Malformed)));
}

#[test]
fn a_licence_may_be_shared_by_up_to_three_installations() {
    let kp = keys();
    let pk = kp.public_bytes();
    let (a, b, c) = (machine_hash("install-a"), machine_hash("install-b"), machine_hash("install-c"));
    let token = issue(&kp, &payload(Plan::SupporterLifetime, None, vec![a.clone(), b.clone(), c.clone()]));
    for m in [&a, &b, &c] {
        assert!(verify(&pk, &token, Some(m)).is_ok());
    }
    assert_eq!(verify(&pk, &token, Some(&machine_hash("install-d"))), Err(LicenseError::MachineMismatch));
    assert_eq!(verify(&pk, &token, None), Err(LicenseError::MachineMismatch));

    let four = issue(&kp, &payload(Plan::SupporterLifetime, None, vec![a, b, c, machine_hash("d")]));
    assert_eq!(verify(&pk, &four, None), Err(LicenseError::TooManyMachines));

    // a licence not tied to an installation works anywhere
    let free = issue(&kp, &payload(Plan::SupporterLifetime, None, vec![]));
    assert!(verify(&pk, &free, Some("whatever")).is_ok());
}

#[test]
fn the_encrypted_store_round_trips_and_resists_tampering() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config").join("license.bin");
    let store = LicenseStore::new(&path, "install-1");
    assert_eq!(store.load().unwrap(), None);

    store.save("IMS1.payload.signature").unwrap();
    let raw = std::fs::read(&path).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("payload"), "the token must not be stored in clear");
    assert_eq!(store.load().unwrap().as_deref(), Some("IMS1.payload.signature"));

    // another installation cannot read it
    assert!(matches!(LicenseStore::new(&path, "install-2").load(), Err(StoreError::Corrupted)));

    // flipped byte
    let mut bad = raw.clone();
    let last = bad.len() - 1;
    bad[last] ^= 0xFF;
    std::fs::write(&path, bad).unwrap();
    assert!(matches!(store.load(), Err(StoreError::Corrupted)));

    store.clear().unwrap();
    assert_eq!(store.load().unwrap(), None);
    store.clear().unwrap(); // idempotent
}

#[tokio::test]
async fn optional_refresh_talks_to_the_licence_server() {
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let s = MockServer::start().await;
    Mock::given(method("POST")).and(path("/refresh")).and(body_json(serde_json::json!({"token": "old"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"token": "new"}))).mount(&s).await;
    let http = reqwest::Client::new();
    assert_eq!(refresh(&http, &format!("{}/refresh", s.uri()), "old").await.unwrap(), "new");
    // server down / error: reported, never panics
    assert!(refresh(&http, "http://127.0.0.1:1/refresh", "old").await.is_err());
}

// ---------------------------------------------------------------- feature gating (CA4, CA5, CA6)

fn gate(status: LicenseStatus) -> FeatureGate {
    FeatureGate::new(status)
}

#[test]
fn ca4_core_features_are_never_gated_without_a_licence() {
    let g = gate(LicenseStatus::None);
    for f in CORE_FEATURES {
        assert!(g.core_available(f), "core feature {f} must be available without a licence");
    }
    // none of the gated features may be a core feature
    for f in Feature::ALL {
        assert!(!CORE_FEATURES.contains(&f.key()), "{} is both core and gated", f.key());
        assert!(!g.is_enabled(f), "advanced feature {} must be off without a licence", f.key());
    }
}

#[test]
fn ca4_the_core_list_covers_what_the_brief_promises() {
    for required in ["playback", "subtitles", "bilingual_subtitles", "local_library", "metadata_catalog", "dictionary_on_click", "pitch_preserving_slowdown", "ab_loop"] {
        assert!(CORE_FEATURES.contains(&required), "{required} missing from CORE_FEATURES");
    }
}

#[test]
fn ca5_an_expired_monthly_licence_disables_advanced_features_but_not_core() {
    let kp = keys();
    let token = issue(&kp, &payload(Plan::SupporterMonthly, Some(NOW), vec![]));
    let status = evaluate(&kp.public_bytes(), Some(&token), NOW + 30 * DAY, None);
    assert!(matches!(status, LicenseStatus::Expired(_)));
    let g = gate(status);
    for f in Feature::ALL {
        assert!(!g.is_enabled(f));
    }
    for f in CORE_FEATURES {
        assert!(g.core_available(f));
    }
}

#[test]
fn an_active_licence_unlocks_every_advanced_feature() {
    let kp = keys();
    let token = issue(&kp, &payload(Plan::SupporterLifetime, None, vec![]));
    let g = gate(evaluate(&kp.public_bytes(), Some(&token), NOW, None));
    for f in Feature::ALL {
        assert!(g.is_enabled(f), "{}", f.key());
    }
}

#[test]
fn ca6_verification_is_pure_and_needs_no_network() {
    // plain #[test]: no async runtime, no HTTP client involved; verify/evaluate are synchronous
    // and do no I/O, so cutting the network cannot change the outcome.
    let kp = keys();
    let token = issue(&kp, &payload(Plan::SupporterLifetime, None, vec![]));
    let status = evaluate(&kp.public_bytes(), Some(&token), NOW, None);
    assert!(status.is_active());
}

#[test]
fn the_support_notice_is_explicit() {
    assert!(SUPPORT_NOTICE_FR.contains("Vous n'achetez pas de contenu"));
    assert!(SUPPORT_NOTICE_FR.contains("Vous soutenez l'application"));
    assert!(SUPPORT_NOTICE_EN.contains("not buying content"));
}
