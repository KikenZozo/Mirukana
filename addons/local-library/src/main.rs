//! `local-library-addon [config.toml]` — serves the folder named in the configuration on http://127.0.0.1:<port>.

use addon_local_library::{config::Config, scan, server};

#[tokio::main]
async fn main() {
    let cfg = match std::env::args().nth(1) {
        Some(path) => Config::load(std::path::Path::new(&path)),
        None => Config::from_env(),
    };
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration error: {e}\nusage: local-library-addon [config.toml]   (see addons/local-library/README.md)");
            std::process::exit(2);
        }
    };
    let library = scan::scan(&cfg);
    println!("{} video file(s) found in {}", library.items.len(), cfg.library_path.display());
    let listener = match tokio::net::TcpListener::bind((cfg.bind.as_str(), cfg.port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {}:{}: {e}", cfg.bind, cfg.port);
            std::process::exit(1);
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(cfg.port);
    let state = server::build_state(&cfg, library, port);
    if !state.ffmpeg {
        println!("ffmpeg not found: posters are disabled (everything else works)");
    }
    println!("addon on http://127.0.0.1:{port}   — add http://127.0.0.1:{port}/manifest.json in the application's Addons screen");
    if let Err(e) = axum::serve(listener, server::router(state, &cfg.allowed_origins)).await {
        eprintln!("server stopped: {e}");
        std::process::exit(1);
    }
}
