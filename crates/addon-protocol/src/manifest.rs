//! Addon manifest (`GET {baseUrl}/manifest.json`) and its validation.

use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

/// Highest protocol version this client understands. Manifests may omit `protocolVersion`
/// (meaning `1`); a higher value is rejected at install time.
pub const SUPPORTED_PROTOCOL_VERSION: u32 = 1;

/// Content types an addon can declare.
pub const KNOWN_TYPES: [&str; 4] = ["movie", "series", "anime", "other"];

/// The resources an addon can provide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResourceName {
    Catalog,
    Meta,
    Stream,
    Subtitles,
}

impl ResourceName {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Catalog => "catalog",
            Self::Meta => "meta",
            Self::Stream => "stream",
            Self::Subtitles => "subtitles",
        }
    }
}

/// A resource declaration: what the addon serves, for which types and id prefixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Resource {
    pub name: ResourceName,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    #[serde(default, rename = "idPrefixes", skip_serializing_if = "Vec::is_empty")]
    pub id_prefixes: Vec<String>,
}

impl<'de> Deserialize<'de> for Resource {
    /// Accepts the object form and the shorthand string form (`"stream"`).
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Short(ResourceName),
            Full {
                name: ResourceName,
                #[serde(default)]
                types: Vec<String>,
                #[serde(default, rename = "idPrefixes")]
                id_prefixes: Vec<String>,
            },
        }
        Ok(match Raw::deserialize(d)? {
            Raw::Short(name) => Resource { name, types: Vec::new(), id_prefixes: Vec::new() },
            Raw::Full { name, types, id_prefixes } => Resource { name, types, id_prefixes },
        })
    }
}

/// A catalog an addon exposes (`GET {baseUrl}/catalog/{type}/{id}.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    pub name: String,
}

/// The addon manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// Unique, reverse-domain identifier, e.g. `com.example.anime-sources`.
    pub id: String,
    /// Semantic version of the addon.
    pub version: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Content types the addon handles.
    pub types: Vec<String>,
    /// Optional: a sources-only addon has no catalog.
    #[serde(default)]
    pub catalogs: Vec<Catalog>,
    pub resources: Vec<Resource>,
    #[serde(default, rename = "idPrefixes", skip_serializing_if = "Option::is_none")]
    pub id_prefixes: Option<Vec<String>>,
    /// Protocol version spoken by the addon (default 1).
    #[serde(default = "default_protocol_version", rename = "protocolVersion")]
    pub protocol_version: u32,
}

fn default_protocol_version() -> u32 {
    1
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ManifestError {
    #[error("manifest is not valid JSON for the addon protocol: {0}")]
    Schema(String),
    #[error("invalid addon id `{0}`: use a reverse-domain name such as `com.example.my-addon`")]
    InvalidId(String),
    #[error("invalid version `{0}`: expected a semantic version (e.g. 1.2.3)")]
    InvalidVersion(String),
    #[error("the manifest has no name")]
    EmptyName,
    #[error("the manifest declares no resource")]
    NoResources,
    #[error("the manifest declares no content type")]
    NoTypes,
    #[error("unsupported protocol version {found} (this application supports up to {supported})")]
    UnsupportedProtocol { found: u32, supported: u32 },
    #[error("the catalog resource is declared but the manifest has no catalog")]
    CatalogWithoutCatalogs,
}

impl Manifest {
    /// Parses and validates a manifest from JSON text.
    pub fn parse(json: &str) -> Result<Manifest, ManifestError> {
        let m: Manifest = serde_json::from_str(json).map_err(|e| ManifestError::Schema(e.to_string()))?;
        m.validate()?;
        Ok(m)
    }

    /// Checks everything that can be checked without talking to the addon.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if !is_reverse_domain(&self.id) {
            return Err(ManifestError::InvalidId(self.id.clone()));
        }
        if semver::Version::parse(&self.version).is_err() {
            return Err(ManifestError::InvalidVersion(self.version.clone()));
        }
        if self.name.trim().is_empty() {
            return Err(ManifestError::EmptyName);
        }
        if self.types.is_empty() {
            return Err(ManifestError::NoTypes);
        }
        if self.resources.is_empty() {
            return Err(ManifestError::NoResources);
        }
        if self.protocol_version > SUPPORTED_PROTOCOL_VERSION {
            return Err(ManifestError::UnsupportedProtocol {
                found: self.protocol_version,
                supported: SUPPORTED_PROTOCOL_VERSION,
            });
        }
        if self.provides(ResourceName::Catalog) && self.catalogs.is_empty() {
            return Err(ManifestError::CatalogWithoutCatalogs);
        }
        Ok(())
    }

    /// Does the addon declare this resource at all?
    pub fn provides(&self, name: ResourceName) -> bool {
        self.resources.iter().any(|r| r.name == name)
    }

    /// Should this addon be asked for `resource` about `kind` / `id`?
    /// Empty `types` / `idPrefixes` on a resource fall back to the manifest-level ones; empty
    /// means "everything".
    pub fn handles(&self, resource: ResourceName, kind: &str, id: &str) -> bool {
        self.resources.iter().filter(|r| r.name == resource).any(|r| {
            let types = if r.types.is_empty() { &self.types } else { &r.types };
            let type_ok = types.is_empty() || types.iter().any(|t| t == kind);
            let prefixes: &[String] = if !r.id_prefixes.is_empty() {
                &r.id_prefixes
            } else {
                self.id_prefixes.as_deref().unwrap_or(&[])
            };
            let prefix_ok = prefixes.is_empty() || prefixes.iter().any(|p| id.starts_with(p.as_str()));
            type_ok && prefix_ok
        })
    }
}

/// `com.example.addon`: at least two dot-separated segments of `[a-z0-9-]`, none empty.
fn is_reverse_domain(id: &str) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    parts.len() >= 2
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                && !p.starts_with('-')
                && !p.ends_with('-')
        })
}
