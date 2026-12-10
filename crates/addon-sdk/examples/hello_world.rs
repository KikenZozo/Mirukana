//! "Hello world" addon: one test stream, served from a local directory.
//!
//! This example is documentation. It is **never** shipped with the application and installs
//! nothing by itself: run it, then add `http://127.0.0.1:7000` in the application's Addons screen.
//!
//! ```text
//! mkdir -p media && cp some-public-domain-video.webm media/test.webm
//! cargo run -p addon-sdk --example hello_world
//! ```
//!
//! Put only a file you have the right to use in `media/` (public domain, your own recording…).

use addon_protocol::{Manifest, Meta, MetaPreview, Stream, Subtitle};
use addon_sdk::{router, Addon};
use tower_http::services::ServeDir;

const PORT: u16 = 7000;

struct HelloWorld;

impl Addon for HelloWorld {
    fn manifest(&self) -> Manifest {
        Manifest::parse(
            r#"{
              "id": "com.example.hello-world",
              "version": "0.1.0",
              "name": "Hello world",
              "description": "Reference addon: one test video from ./media",
              "types": ["movie", "anime"],
              "catalogs": [{ "type": "movie", "id": "hello", "name": "Hello" }],
              "resources": ["catalog", "meta", "stream", "subtitles"],
              "idPrefixes": ["hello:", "anilist:"]
            }"#,
        )
        .expect("the example manifest is valid")
    }

    async fn catalog(&self, _kind: &str, _id: &str) -> Vec<MetaPreview> {
        vec![MetaPreview { id: "hello:test".into(), kind: "movie".into(), name: "Test video".into(), poster: None, year: None }]
    }

    async fn meta(&self, _kind: &str, id: &str) -> Option<Meta> {
        (id == "hello:test").then(|| Meta {
            id: id.into(),
            kind: "movie".into(),
            name: "Test video".into(),
            description: "A file served from ./media by the hello-world addon.".into(),
            poster: None,
            background: None,
            genres: vec![],
            year: None,
        })
    }

    /// Answers every `hello:` / `anilist:` id with the same local test file, so the whole
    /// application flow can be tried with any title.
    async fn streams(&self, _kind: &str, _id: &str) -> Vec<Stream> {
        vec![
            Stream {
                name: Some("Local test file 480p".into()),
                title: Some("media/test.webm".into()),
                url: Some(format!("http://127.0.0.1:{PORT}/media/test.webm")),
                ..Default::default()
            },
            // Demonstrates how the application shows a source it cannot play yet.
            Stream {
                name: Some("Example hash-only source 1080p".into()),
                info_hash: Some("0000000000000000000000000000000000000000".into()),
                ..Default::default()
            },
        ]
    }

    async fn subtitles(&self, _kind: &str, _id: &str) -> Vec<Subtitle> {
        ["ja", "en"]
            .iter()
            .map(|l| Subtitle {
                id: format!("hello-{l}"),
                url: format!("http://127.0.0.1:{PORT}/media/test.{l}.srt"),
                lang: l.to_string(),
                addon_id: None,
            })
            .collect()
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let app = router(HelloWorld).nest_service("/media", ServeDir::new("media"));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", PORT)).await?;
    println!("hello-world addon on http://127.0.0.1:{PORT}  (manifest: /manifest.json)");
    axum::serve(listener, app).await
}
