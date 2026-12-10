//! Feature flags — **distinct from Supporter gating** ([`licensing::FeatureGate`]).
//!
//! * `SupporterOnly`: early access. On only with an active Supporter licence ([`Feature::EarlyAccess`])
//!   and when the flag's `default` is true; the UI shows an "Expérimental" badge.
//! * `DevOnly`: switched with the environment variable `IMMERSION_FLAG_<NAME>` (`1`/`true`).
//! * `All`: progressive rollout — everyone gets `default` (flip it when the rollout reaches 100 %).

use licensing::{Feature, FeatureGate};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EnabledFor {
    SupporterOnly,
    All,
    DevOnly,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Flag {
    pub flag_name: &'static str,
    pub description: &'static str,
    pub enabled_for: EnabledFor,
    pub default: bool,
}

/// The registry. Nothing here gates a basic (C3) feature.
pub const FLAGS: &[Flag] = &[
    Flag {
        flag_name: "experimental_compact_player",
        description: "Lecteur compact : sous-titres resserrés sous la vidéo",
        enabled_for: EnabledFor::SupporterOnly,
        default: true,
    },
    Flag {
        flag_name: "progressive_new_poster_grid",
        description: "Nouvelle grille d'affiches (déploiement progressif)",
        enabled_for: EnabledFor::All,
        default: false,
    },
    Flag {
        flag_name: "dev_debug_panel",
        description: "Panneau de débogage (développeurs)",
        enabled_for: EnabledFor::DevOnly,
        default: false,
    },
];

pub fn env_var_name(flag: &str) -> String {
    format!("IMMERSION_FLAG_{}", flag.to_uppercase())
}

/// `env` looks an environment variable up (injectable for tests).
pub fn is_enabled(flag: &Flag, gate: &FeatureGate, env: &dyn Fn(&str) -> Option<String>) -> bool {
    match flag.enabled_for {
        EnabledFor::SupporterOnly => gate.is_enabled(Feature::EarlyAccess) && flag.default,
        EnabledFor::All => flag.default,
        EnabledFor::DevOnly => match env(&env_var_name(flag.flag_name)).as_deref() {
            Some("1" | "true") => true,
            Some("0" | "false") => false,
            _ => flag.default,
        },
    }
}

pub fn find(name: &str) -> Option<&'static Flag> {
    FLAGS.iter().find(|f| f.flag_name == name)
}

/// For the UI: every flag with its state and whether it carries the "Expérimental" badge.
pub fn snapshot(gate: &FeatureGate, env: &dyn Fn(&str) -> Option<String>) -> Vec<serde_json::Value> {
    FLAGS
        .iter()
        .map(|f| {
            serde_json::json!({
                "flag_name": f.flag_name,
                "description": f.description,
                "enabled_for": f.enabled_for,
                "enabled": is_enabled(f, gate, env),
                "experimental": f.enabled_for == EnabledFor::SupporterOnly,
            })
        })
        .collect()
}
