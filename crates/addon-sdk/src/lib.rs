//! # addon-sdk
//!
//! Write an addon by implementing [`Addon`] and serving it with [`router`] / [`serve`].
//! The crate depends only on the public protocol; it contains no content and no source.
//!
//! ```no_run
//! use addon_sdk::{Addon, serve};
//! use addon_protocol::{Manifest, Stream};
//!
//! struct Mine;
//! impl Addon for Mine {
//!     fn manifest(&self) -> Manifest {
//!         Manifest::parse(r#"{"id":"com.example.mine","version":"0.1.0","name":"Mine",
//!             "types":["movie"],"resources":["stream"]}"#).unwrap()
//!     }
//!     async fn streams(&self, _kind: &str, _id: &str) -> Vec<Stream> { Vec::new() }
//! }
//!
//! # async fn run() -> std::io::Result<()> {
//! serve(Mine, "127.0.0.1:7000").await
//! # }
//! ```

use std::sync::Arc;

use addon_protocol::{Manifest, Meta, MetaPreview, Stream, Subtitle};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::get;
use axum::Router;
use serde_json::json;
use tower_http::cors::CorsLayer;

/// What an addon implements. Only [`Addon::manifest`] is mandatory; every other resource
/// defaults to "nothing", which is exactly what a manifest that does not declare it promises.
pub trait Addon: Send + Sync + 'static {
    fn manifest(&self) -> Manifest;

    fn catalog(&self, _kind: &str, _id: &str) -> impl std::future::Future<Output = Vec<MetaPreview>> + Send {
        async { Vec::new() }
    }
    fn meta(&self, _kind: &str, _id: &str) -> impl std::future::Future<Output = Option<Meta>> + Send {
        async { None }
    }
    fn streams(&self, _kind: &str, _id: &str) -> impl std::future::Future<Output = Vec<Stream>> + Send {
        async { Vec::new() }
    }
    fn subtitles(&self, _kind: &str, _id: &str) -> impl std::future::Future<Output = Vec<Subtitle>> + Send {
        async { Vec::new() }
    }
}

/// `{id}.json` → `{id}`
fn strip_json(s: &str) -> &str {
    s.strip_suffix(".json").unwrap_or(s)
}

/// Builds the router with the five standard endpoints and permissive CORS (clients are
/// WebViews / native apps, not browsers on arbitrary origins).
pub fn router<A: Addon>(addon: A) -> Router {
    let state = Arc::new(addon);
    Router::new()
        .route("/manifest.json", get(|State(a): State<Arc<A>>| async move { Json(a.manifest()) }))
        .route(
            "/catalog/{kind}/{id}",
            get(|State(a): State<Arc<A>>, Path((kind, id)): Path<(String, String)>| async move {
                Json(json!({ "metas": a.catalog(&kind, strip_json(&id)).await }))
            }),
        )
        .route(
            "/meta/{kind}/{id}",
            get(|State(a): State<Arc<A>>, Path((kind, id)): Path<(String, String)>| async move {
                match a.meta(&kind, strip_json(&id)).await {
                    Some(m) => Json(json!({ "meta": m })).into_response(),
                    None => (StatusCode::NOT_FOUND, Json(json!({ "error": "unknown id" }))).into_response(),
                }
            }),
        )
        .route(
            "/stream/{kind}/{id}",
            get(|State(a): State<Arc<A>>, Path((kind, id)): Path<(String, String)>| async move {
                Json(json!({ "streams": a.streams(&kind, strip_json(&id)).await }))
            }),
        )
        .route(
            "/subtitles/{kind}/{id}",
            get(|State(a): State<Arc<A>>, Path((kind, id)): Path<(String, String)>| async move {
                Json(json!({ "subtitles": a.subtitles(&kind, strip_json(&id)).await }))
            }),
        )
        .layer(CorsLayer::permissive())
        .with_state(state)
}

/// Serves an addon on `addr` until the process stops.
pub async fn serve<A: Addon>(addon: A, addr: &str) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router(addon)).await
}
