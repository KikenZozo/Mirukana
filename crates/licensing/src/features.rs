//! Centralized feature gating.
//!
//! [`Feature`] lists **only** advanced / experimental features. Everything in
//! [`CORE_FEATURES`] is always available, with or without a licence, and must never be added to
//! the [`Feature`] enum — a test enforces it.

use crate::token::LicenseStatus;

/// The support notice shown when a user chooses to support the project and in the terms.
pub const SUPPORT_NOTICE_FR: &str = "Vous soutenez l'application et son développement. Vous n'achetez pas de contenu.";
/// English version of [`SUPPORT_NOTICE_FR`].
pub const SUPPORT_NOTICE_EN: &str = "You are supporting the app and its development. You are not buying content.";

/// Basic features: free forever, never degraded, never behind a licence, no watermark.
pub const CORE_FEATURES: &[&str] = &[
    "playback",
    "subtitles",
    "bilingual_subtitles",
    "local_library",
    "metadata_catalog",
    "dictionary_on_click",
    "pitch_preserving_slowdown",
    "ab_loop",
    // The user's own data is never held hostage: raw backup/restore and dictionary installation are free.
    "backup_export_csv",
    "backup_export_json",
    "backup_import",
    "dictionary_install",
];

/// Advanced features unlocked by the supporter plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feature {
    MultipleProfiles,
    ImmersionStats,
    AnkiExport,
    CloudSync,
    AdvancedStreamFilters,
    EarlyAccess,
    GrammarAnalysis,
    ImmersionGoals,
}

impl Feature {
    pub const ALL: [Feature; 8] = [
        Feature::MultipleProfiles,
        Feature::ImmersionStats,
        Feature::AnkiExport,
        Feature::CloudSync,
        Feature::AdvancedStreamFilters,
        Feature::EarlyAccess,
        Feature::GrammarAnalysis,
        Feature::ImmersionGoals,
    ];

    /// Stable identifier (used by the UI and by tests).
    pub fn key(self) -> &'static str {
        match self {
            Feature::MultipleProfiles => "multiple_profiles",
            Feature::ImmersionStats => "immersion_stats",
            Feature::AnkiExport => "anki_export",
            Feature::CloudSync => "cloud_sync",
            Feature::AdvancedStreamFilters => "advanced_stream_filters",
            Feature::EarlyAccess => "early_access",
            Feature::GrammarAnalysis => "grammar_analysis",
            Feature::ImmersionGoals => "immersion_goals",
        }
    }
}

/// The single place where "is this enabled?" is answered.
#[derive(Debug, Clone)]
pub struct FeatureGate {
    status: LicenseStatus,
}

impl FeatureGate {
    pub fn new(status: LicenseStatus) -> Self {
        Self { status }
    }

    pub fn status(&self) -> &LicenseStatus {
        &self.status
    }

    /// Advanced features: on only with an active supporter licence.
    pub fn is_enabled(&self, feature: Feature) -> bool {
        let _ = feature; // every advanced feature currently shares the supporter plan
        self.status.is_active()
    }

    /// Basic features: always on. Exists so that callers have one explicit, tested answer.
    pub fn core_available(&self, name: &str) -> bool {
        CORE_FEATURES.contains(&name)
    }
}
