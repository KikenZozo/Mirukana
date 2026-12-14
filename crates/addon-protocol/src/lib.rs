//! # addon-protocol
//!
//! The public addon protocol of the immersion player: manifest, resource types, an HTTP client
//! and an aggregator that queries many addons in parallel.
//!
//! The application ships **no addon** and no content. It only speaks this protocol; every addon
//! is installed by the user, from a URL the user chooses, and is operated by a third party.
//! See `docs/addon-protocol.md` for the full specification.

#[cfg(feature = "client")]
pub mod aggregate;
#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "client")]
pub mod health;
pub mod manifest;
pub mod types;

#[cfg(feature = "client")]
pub use aggregate::{Aggregate, AddonFailure, FailureKind, InstalledAddon, aggregate_catalog, aggregate_streams, aggregate_streams_multi, aggregate_subtitles, aggregate_subtitles_multi};
#[cfg(feature = "client")]
pub use client::{AddonClient, ClientConfig, ClientError, normalize_base_url};
#[cfg(feature = "client")]
pub use health::{Backoff, HealthTracker};
pub use manifest::{Catalog, Manifest, ManifestError, Resource, ResourceName, SUPPORTED_PROTOCOL_VERSION};
pub use types::{Meta, MetaPreview, Stream, Subtitle};
