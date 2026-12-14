//! `cargo run -p nyaa-addon` → serves on 127.0.0.1:7010; add `http://127.0.0.1:7010` in the application's Addons screen.
//!
//! Environment: `NYAA_ADDON_ADDR` (listen address), `NYAA_ENDPOINT`, `ANILIST_ENDPOINT` (tests, mirrors).

use nyaa_addon::{Config, Nyaa};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let addr = std::env::var("NYAA_ADDON_ADDR").unwrap_or_else(|_| "127.0.0.1:7010".into());
    let mut cfg = Config::default();
    if let Ok(u) = std::env::var("NYAA_ENDPOINT") {
        cfg.nyaa = u;
    }
    if let Ok(u) = std::env::var("ANILIST_ENDPOINT") {
        cfg.anilist = u;
    }
    eprintln!("nyaa-addon: listening on http://{addr}  (add this address in the Addons screen)");
    addon_sdk::serve(Nyaa::new(cfg), &addr).await
}
