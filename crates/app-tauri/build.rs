//! Injects the two **public** keys at build time. There is deliberately **no default**:
//!
//! * `IMMERSION_LICENSE_PUBLIC_KEY` — base64, 32 bytes (from `licensectl keygen`): verifies Supporter licences.
//! * `IMMERSION_UPDATER_PUBLIC_KEY` — the content of the `.pub` file from `cargo tauri signer generate`: verifies updates.
//!
//! If one is missing the build fails. Local development opts in explicitly with `--features dev-keys`, which
//! uses the clearly-labelled keys in `dev-keys/` (their secret halves are public: never ship such a build).
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{env, fs, path::PathBuf};

fn from_env_or_dev(var: &str, dev_file: &str, dev: bool) -> String {
    match env::var(var).ok().filter(|v| !v.trim().is_empty()) {
        Some(v) => v.trim().to_string(),
        None if dev => {
            let p = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("dev-keys").join(dev_file);
            println!("cargo:rerun-if-changed={}", p.display());
            fs::read_to_string(&p).unwrap_or_else(|e| panic!("cannot read dev key {}: {e}", p.display())).trim().to_string()
        }
        None => panic!(
            "\n\n  {var} is not set.\n  Release builds must inject the real public keys (see docs/release.md).\n  For local development only: build with `--features dev-keys` (labelled, INSECURE dev keys).\n"
        ),
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=IMMERSION_LICENSE_PUBLIC_KEY");
    println!("cargo:rerun-if-env-changed=IMMERSION_UPDATER_PUBLIC_KEY");
    let dev = env::var("CARGO_FEATURE_DEV_KEYS").is_ok();

    let lic = from_env_or_dev("IMMERSION_LICENSE_PUBLIC_KEY", "DEV_license_public.key", dev);
    let bytes: [u8; 32] = STANDARD
        .decode(&lic)
        .ok()
        .and_then(|v| v.try_into().ok())
        .unwrap_or_else(|| panic!("IMMERSION_LICENSE_PUBLIC_KEY must be base64 of exactly 32 bytes"));
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    println!("cargo:rustc-env=IMMERSION_PUBKEY_HEX={hex}");

    let upd = from_env_or_dev("IMMERSION_UPDATER_PUBLIC_KEY", "DEV_updater_public.key", dev);
    if STANDARD.decode(&upd).is_err() {
        panic!("IMMERSION_UPDATER_PUBLIC_KEY must be the base64 content of the minisign .pub file produced by `cargo tauri signer generate`");
    }
    // merge the updater key into the Tauri config for this build (tauri.conf.json carries no key)
    let mut cfg: serde_json::Value = env::var("TAURI_CONFIG").ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| serde_json::json!({}));
    cfg["plugins"]["updater"]["pubkey"] = serde_json::Value::String(upd);
    env::set_var("TAURI_CONFIG", cfg.to_string());
    println!("cargo:rustc-env=IMMERSION_KEYS_DEV={}", u8::from(dev));

    tauri_build::build();
}
