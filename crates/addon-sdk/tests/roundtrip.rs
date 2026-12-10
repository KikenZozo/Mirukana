//! The SDK server and the protocol client must understand each other.

use addon_protocol::{normalize_base_url, AddonClient, Manifest, MetaPreview, Stream};
use addon_sdk::{router, Addon};

struct Demo;

impl Addon for Demo {
    fn manifest(&self) -> Manifest {
        Manifest::parse(
            r#"{"id":"com.example.demo","version":"1.0.0","name":"Demo","types":["movie"],
                "catalogs":[{"type":"movie","id":"all","name":"All"}],
                "resources":["catalog","stream"]}"#,
        )
        .unwrap()
    }
    async fn catalog(&self, _k: &str, _i: &str) -> Vec<MetaPreview> {
        vec![MetaPreview { id: "demo:1".into(), kind: "movie".into(), name: "One".into(), poster: None, year: Some(2020) }]
    }
    async fn streams(&self, _k: &str, id: &str) -> Vec<Stream> {
        vec![Stream {
            name: None,
            title: Some(format!("for {id}")),
            url: Some("https://cdn.example/demo.mp4".into()),
            info_hash: None,
            file_idx: None,
            addon_id: None,
            ..Default::default()
        }]
    }
}

async fn spawn() -> url::Url {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(Demo)).await.unwrap() });
    normalize_base_url(&format!("http://{addr}")).unwrap()
}

#[tokio::test]
async fn sdk_server_speaks_the_protocol() {
    let base = spawn().await;
    let c = AddonClient::new(std::sync::Arc::new(immersion_platform::ReqwestHttp::new()), addon_protocol::ClientConfig::default());
    let m = c.manifest(&base).await.unwrap();
    assert_eq!(m.id, "com.example.demo");
    let cat = c.catalog(&base, "movie", "all").await.unwrap();
    assert_eq!(cat[0].id, "demo:1");
    // ids with special characters survive the URL round-trip
    let s = c.streams(&base, "movie", "demo:a b/c").await.unwrap();
    assert_eq!(s.items.len(), 1);
    assert_eq!(s.items[0].title.as_deref(), Some("for demo:a b/c"));
    // resources the addon did not implement answer "nothing", not an error
    assert!(c.subtitles(&base, "movie", "x").await.unwrap().items.is_empty());
}

#[tokio::test]
async fn unknown_meta_is_a_404() {
    let base = spawn().await;
    let err = AddonClient::new(std::sync::Arc::new(immersion_platform::ReqwestHttp::new()), addon_protocol::ClientConfig::default()).meta(&base, "movie", "nope").await.unwrap_err();
    assert!(matches!(err, addon_protocol::ClientError::Status(404)), "{err:?}");
}
