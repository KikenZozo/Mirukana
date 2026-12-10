use addon_protocol::{Manifest, ManifestError, ResourceName, SUPPORTED_PROTOCOL_VERSION};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn full_manifest_round_trips_to_the_normalized_snapshot() {
    let m = Manifest::parse(&fixture("manifest_full.json")).expect("valid manifest");
    let got = serde_json::to_value(&m).unwrap();
    let want: serde_json::Value = serde_json::from_str(&fixture("manifest_full.normalized.json")).unwrap();
    assert_eq!(got, want);
}

#[test]
fn shorthand_resource_strings_are_accepted() {
    let m = Manifest::parse(&fixture("manifest_full.json")).unwrap();
    assert!(m.provides(ResourceName::Subtitles));
    assert!(m.provides(ResourceName::Stream));
    assert!(!m.provides(ResourceName::Meta));
}

fn minimal(extra: &str) -> String {
    format!(
        r#"{{"id":"com.example.a","version":"0.1.0","name":"A","types":["movie"],"resources":["stream"]{extra}}}"#
    )
}

#[test]
fn minimal_sources_only_addon_has_no_catalog() {
    let m = Manifest::parse(&minimal("")).unwrap();
    assert!(m.catalogs.is_empty());
    assert_eq!(m.protocol_version, 1);
}

#[test]
fn invalid_manifests_are_rejected_with_a_precise_error() {
    let bad_id = minimal("").replace("com.example.a", "NotReverseDomain");
    assert!(matches!(Manifest::parse(&bad_id), Err(ManifestError::InvalidId(_))));

    let one_segment = minimal("").replace("com.example.a", "single");
    assert!(matches!(Manifest::parse(&one_segment), Err(ManifestError::InvalidId(_))));

    let bad_version = minimal("").replace("0.1.0", "one");
    assert!(matches!(Manifest::parse(&bad_version), Err(ManifestError::InvalidVersion(_))));

    let no_name = minimal("").replace("\"A\"", "\"  \"");
    assert_eq!(Manifest::parse(&no_name), Err(ManifestError::EmptyName));

    let no_resources = minimal("").replace("[\"stream\"]", "[]");
    assert_eq!(Manifest::parse(&no_resources), Err(ManifestError::NoResources));

    let no_types = minimal("").replace("[\"movie\"]", "[]");
    assert_eq!(Manifest::parse(&no_types), Err(ManifestError::NoTypes));

    let catalog_missing = minimal("").replace("[\"stream\"]", "[\"catalog\"]");
    assert_eq!(Manifest::parse(&catalog_missing), Err(ManifestError::CatalogWithoutCatalogs));

    assert!(matches!(Manifest::parse("{}"), Err(ManifestError::Schema(_))));
    assert!(matches!(Manifest::parse("not json"), Err(ManifestError::Schema(_))));
}

#[test]
fn a_newer_protocol_version_is_refused() {
    let future = minimal(&format!(",\"protocolVersion\":{}", SUPPORTED_PROTOCOL_VERSION + 1));
    assert_eq!(
        Manifest::parse(&future),
        Err(ManifestError::UnsupportedProtocol { found: SUPPORTED_PROTOCOL_VERSION + 1, supported: SUPPORTED_PROTOCOL_VERSION })
    );
}

#[test]
fn handles_respects_types_and_id_prefixes() {
    let m = Manifest::parse(&fixture("manifest_full.json")).unwrap();
    // stream resource: anilist: prefix, movie/series
    assert!(m.handles(ResourceName::Stream, "series", "anilist:127230"));
    assert!(!m.handles(ResourceName::Stream, "series", "kitsu:1"));
    assert!(!m.handles(ResourceName::Stream, "other", "anilist:1"));
    // subtitles resource has no own filter: falls back to the manifest-level types / prefixes
    assert!(m.handles(ResourceName::Subtitles, "movie", "tt0111161"));
    assert!(!m.handles(ResourceName::Subtitles, "movie", "zz"));
    // not provided at all
    assert!(!m.handles(ResourceName::Meta, "movie", "anilist:1"));
}
