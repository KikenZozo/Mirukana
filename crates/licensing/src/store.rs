//! Encrypted local storage of the licence token (ChaCha20-Poly1305).
//!
//! Threat model: the file is not readable or editable by casual inspection and is bound to the
//! installation id. Authenticity comes from the Ed25519 signature, not from this encryption.

use std::fs;
use std::path::PathBuf;

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use rand::RngCore;
use sha2::{Digest, Sha256};
use thiserror::Error;

const MAGIC: &[u8; 5] = b"IMLS1";

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("licence file error: {0}")]
    Io(String),
    #[error("the stored licence is unreadable (different installation or corrupted file)")]
    Corrupted,
}

pub struct LicenseStore {
    path: PathBuf,
    key: [u8; 32],
}

impl LicenseStore {
    /// `install_id` is the random id generated at first run and kept in the config folder.
    pub fn new(path: impl Into<PathBuf>, install_id: &str) -> Self {
        let mut h = Sha256::new();
        h.update(b"immersion-license-store-v1:");
        h.update(install_id.as_bytes());
        Self { path: path.into(), key: h.finalize().into() }
    }

    pub fn save(&self, token: &str) -> Result<(), StoreError> {
        let cipher = ChaCha20Poly1305::new((&self.key).into());
        let mut nonce = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let ct = cipher.encrypt(Nonce::from_slice(&nonce), token.as_bytes()).map_err(|_| StoreError::Corrupted)?;
        let mut out = Vec::with_capacity(MAGIC.len() + 12 + ct.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        fs::write(&self.path, out).map_err(|e| StoreError::Io(e.to_string()))
    }

    /// `Ok(None)` when there is no licence file.
    pub fn load(&self) -> Result<Option<String>, StoreError> {
        let data = match fs::read(&self.path) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(StoreError::Io(e.to_string())),
        };
        if data.len() < MAGIC.len() + 12 + 16 || &data[..MAGIC.len()] != MAGIC {
            return Err(StoreError::Corrupted);
        }
        let (nonce, ct) = data[MAGIC.len()..].split_at(12);
        let cipher = ChaCha20Poly1305::new((&self.key).into());
        let pt = cipher.decrypt(Nonce::from_slice(nonce), ct).map_err(|_| StoreError::Corrupted)?;
        String::from_utf8(pt).map(Some).map_err(|_| StoreError::Corrupted)
    }

    pub fn clear(&self) -> Result<(), StoreError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(StoreError::Io(e.to_string())),
        }
    }
}
