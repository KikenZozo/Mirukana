//! Where the licence token is kept. The token is a *signed* statement (Ed25519): storing it in clear is harmless —
//! forging one needs the private key — and it is bound to the installation by the machine hash.

use std::sync::Arc;

use immersion_platform::{SendSync, StorageBackend};

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait LicenseStorage: SendSync {
    async fn load(&self) -> Option<String>;
    async fn save(&self, token: &str) -> Result<(), String>;
    async fn clear(&self) -> Result<(), String>;
}

/// The token in the application storage (the default; used by the web build).
pub struct KvLicenseStorage(pub Arc<dyn StorageBackend>);

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl LicenseStorage for KvLicenseStorage {
    async fn load(&self) -> Option<String> {
        self.0.get_setting("license_token").await.ok().flatten()
    }
    async fn save(&self, token: &str) -> Result<(), String> {
        self.0.put_setting("license_token", token).await.map_err(|e| e.to_string())
    }
    async fn clear(&self) -> Result<(), String> {
        self.0.delete_setting("license_token").await.map_err(|e| e.to_string())
    }
}
