//! Signed licence tokens: `IMS1.<base64url(payload json)>.<base64url(ed25519 signature)>`.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

const PREFIX: &str = "IMS1";

/// A monthly licence keeps working this long after `expires_at`, so that an offline user does
/// not lose features the day the renewal date passes.
pub const GRACE_SECS_MONTHLY: i64 = 3 * 24 * 3600;

/// One licence may be used on a few installations (family laptop, desktop…).
pub const MAX_MACHINES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Plan {
    SupporterMonthly,
    SupporterLifetime,
}

/// What the server signs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicensePayload {
    /// Format version.
    pub v: u8,
    pub license_id: String,
    pub plan: Plan,
    /// Unix seconds.
    pub issued_at: i64,
    /// Unix seconds; `None` for a lifetime licence.
    pub expires_at: Option<i64>,
    /// Hashes of the installations allowed to use the licence (see [`machine_hash`]).
    /// Empty = not tied to an installation. At most [`MAX_MACHINES`].
    #[serde(default)]
    pub machine_ids: Vec<String>,
}

/// A licence whose signature has been verified.
pub type License = LicensePayload;

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum LicenseError {
    #[error("this is not a licence key")]
    Malformed,
    #[error("the signature does not match: the key is not genuine or was modified")]
    BadSignature,
    #[error("unsupported licence format version {0}")]
    UnsupportedVersion(u8),
    #[error("this licence is not registered for this installation")]
    MachineMismatch,
    #[error("the licence lists more than {MAX_MACHINES} installations")]
    TooManyMachines,
}

/// An Ed25519 key pair. The **secret** half stays on the licence server (or the `licensectl`
/// tool); only the public half is embedded in the application.
pub struct KeyPair {
    signing: SigningKey,
}

impl KeyPair {
    #[cfg(feature = "native")]
    pub fn generate() -> Self {
        Self { signing: SigningKey::generate(&mut rand::rngs::OsRng) }
    }
    pub fn from_secret_bytes(bytes: [u8; 32]) -> Self {
        Self { signing: SigningKey::from_bytes(&bytes) }
    }
    pub fn secret_bytes(&self) -> [u8; 32] {
        self.signing.to_bytes()
    }
    pub fn public_bytes(&self) -> [u8; 32] {
        self.signing.verifying_key().to_bytes()
    }
}

/// Signs a payload into a token (server side).
pub fn issue(key: &KeyPair, payload: &LicensePayload) -> String {
    let json = serde_json::to_vec(payload).expect("payload serializes");
    let sig = key.signing.sign(&json);
    format!("{PREFIX}.{}.{}", URL_SAFE_NO_PAD.encode(json), URL_SAFE_NO_PAD.encode(sig.to_bytes()))
}

/// Stable, non-reversible identifier of an installation.
pub fn machine_hash(raw_install_id: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"immersion-license-v1:");
    h.update(raw_install_id.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Verifies signature, format and installation. Does **not** look at the clock: expiry is
/// handled by [`evaluate`]. Pure computation, no I/O, so it works with the network cut.
pub fn verify(public_key: &[u8; 32], token: &str, local_machine_hash: Option<&str>) -> Result<License, LicenseError> {
    let mut parts = token.trim().split('.');
    let (Some(PREFIX), Some(p), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err(LicenseError::Malformed);
    };
    let payload_bytes = URL_SAFE_NO_PAD.decode(p).map_err(|_| LicenseError::Malformed)?;
    let sig_bytes = URL_SAFE_NO_PAD.decode(s).map_err(|_| LicenseError::Malformed)?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| LicenseError::Malformed)?;
    let key = VerifyingKey::from_bytes(public_key).map_err(|_| LicenseError::BadSignature)?;
    key.verify(&payload_bytes, &sig).map_err(|_| LicenseError::BadSignature)?;

    let lic: License = serde_json::from_slice(&payload_bytes).map_err(|_| LicenseError::Malformed)?;
    if lic.v != 1 {
        return Err(LicenseError::UnsupportedVersion(lic.v));
    }
    if lic.machine_ids.len() > MAX_MACHINES {
        return Err(LicenseError::TooManyMachines);
    }
    if !lic.machine_ids.is_empty() {
        match local_machine_hash {
            Some(h) if lic.machine_ids.iter().any(|m| m == h) => {}
            _ => return Err(LicenseError::MachineMismatch),
        }
    }
    Ok(lic)
}

/// What the application knows about the supporter state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LicenseStatus {
    /// No licence stored: everything basic works, advanced features are off.
    None,
    Active(License),
    /// Signature fine but past its expiry (and grace period).
    Expired(License),
    /// A stored key that does not verify.
    Invalid(LicenseError),
}

impl LicenseStatus {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active(_))
    }
}

/// Turns an optional stored token into a status. Never fails: a broken key simply means "not a
/// supporter", the application keeps working.
pub fn evaluate(public_key: &[u8; 32], token: Option<&str>, now_unix: i64, local_machine_hash: Option<&str>) -> LicenseStatus {
    let Some(token) = token else { return LicenseStatus::None };
    match verify(public_key, token, local_machine_hash) {
        Err(e) => LicenseStatus::Invalid(e),
        Ok(lic) => match lic.expires_at {
            None => LicenseStatus::Active(lic),
            Some(exp) => {
                let grace = if lic.plan == Plan::SupporterMonthly { GRACE_SECS_MONTHLY } else { 0 };
                if now_unix <= exp + grace {
                    LicenseStatus::Active(lic)
                } else {
                    LicenseStatus::Expired(lic)
                }
            }
        },
    }
}

#[cfg(feature = "native")]
/// Renewal (optional, needs network): asks the licence server for a fresh token.
pub async fn refresh(http: &reqwest::Client, url: &str, token: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Answer {
        token: String,
    }
    let resp = http
        .post(url)
        .json(&serde_json::json!({ "token": token }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("the licence server answered HTTP {}", resp.status().as_u16()));
    }
    Ok(resp.json::<Answer>().await.map_err(|e| e.to_string())?.token)
}
