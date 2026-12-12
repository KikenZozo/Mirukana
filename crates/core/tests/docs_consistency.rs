//! T12: every `Feature` is documented, tested and has a visible locked state in the UI.

use licensing::{Feature, SUPPORT_NOTICE_FR};
use std::path::PathBuf;

fn read(rel: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

#[test]
fn every_feature_is_in_the_gates_table_with_a_status_and_a_test() {
    let doc = read("../../docs/feature-gates.md");
    let tests = read("../native/tests/supporter_features.rs");
    for f in Feature::ALL {
        let row = doc.lines().find(|l| l.contains(&format!("(`{}`)", f.key()))).unwrap_or_else(|| panic!("{} missing from docs/feature-gates.md", f.key()));
        assert!(row.contains("fonctionnelle") || row.contains("bêta") || row.contains("interface") || row.contains("reportée"), "{}: status missing", f.key());
        // the key is exercised by the locked/unlocked tests
        let variant = format!("{f:?}");
        assert!(tests.contains(&format!("Feature::{variant}")), "{variant} has no test in supporter_features.rs");
    }
}

#[test]
fn the_ui_has_a_locked_state_for_every_feature() {
    let ui = read("../../frontend/app.js");
    for f in Feature::ALL {
        assert!(ui.contains(f.key()), "{} has no label/locked state in the UI", f.key());
    }
    assert!(ui.matches("lockedBox(").count() >= 4 && ui.contains("Fonctionnalité Supporter"));
}

#[test]
fn the_terms_list_the_supporter_features_and_keep_the_support_sentence() {
    let cgu = read("../../docs/CGU.md");
    assert!(cgu.contains("Vous soutenez l'application et son développement. Vous n'achetez pas de contenu."));
    assert_eq!(SUPPORT_NOTICE_FR, "Vous soutenez l'application et son développement. Vous n'achetez pas de contenu.");
    for item in ["profils multiples", "statistiques d'immersion", "Anki", "synchronisation cloud", "filtres de sources", "accès anticipé", "analyse grammaticale", "objectifs d'immersion", "sauvegarde et la restauration", "CC BY-SA 4.0"] {
        assert!(cgu.contains(item), "CGU does not mention `{item}`");
    }
}

#[test]
fn grammar_analysis_is_labelled_beta_in_the_ui_and_the_docs() {
    let ui = read("../../frontend/app.js");
    assert!(ui.contains("Bêta") && ui.contains("Analyse approximative — utilise le dictionnaire et des règles, pas un analyseur morphologique complet."));
    let doc = read("../../docs/feature-gates.md");
    let row = doc.lines().find(|l| l.contains("(`grammar_analysis`)")).unwrap();
    assert!(row.contains("bêta"));
}

#[test]
fn iteration5_docs_and_guards_are_in_place() {
    let release = read("../../docs/release.md");
    assert!(release.starts_with("# Publier une version") && release.contains("Checklist de déblocage"));
    for action in ["Merger #13", "Rendre le dépôt public", "secrets de signature", "immersion-dictionary.yml", "runner Windows", "Pousser le tag"] {
        assert!(release.contains(action), "release.md checklist lacks `{action}`");
    }
    for section in ["## Clés", "## Publier", "## Release du dictionnaire", "## Auto-update", "Rollback", "Vérifier un artefact"] {
        assert!(release.contains(section), "release.md lost `{section}` (it was overwritten once: never again)");
    }
    let arch = read("../../docs/architecture.md");
    assert!(arch.contains("## Limites par plateforme") && arch.contains("## Cible web (itération 6)"));
    for t in ["WasmStorageBackend", "WasmHttpClient", "WasmEventSink", "WasmClock", "wasm-pack build crates/web --target web", "invoke("] {
        assert!(arch.contains(t), "architecture.md lacks `{t}`");
    }
    assert!(read("../../docs/ci.md").contains("skipped-accepted"));
    assert!(read("../../docs/dev-setup.md").contains("rustup target add wasm32-unknown-unknown"));
    assert!(read("../../frontend/app.js").contains("Sur Linux, le ralentissement sans préservation de la hauteur peut couper le son selon la version de WebKitGTK. Utilisez la préservation de la hauteur pour un ralentissement sans coupure."));
    assert!(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/check_wasm_purity.sh")).exists());
    let core = read("Cargo.toml");
    assert!(core.contains("crate-type = [\"cdylib\", \"rlib\"]"));
    let ws = read("../../Cargo.toml");
    assert!(ws.contains("[profile.wasm-release]") && ws.contains("opt-level = \"z\"") && ws.contains("lto = true") && ws.contains("codegen-units = 1"));
}

#[test]
fn iteration6_web_docs_and_artifacts_are_in_place() {
    let web = read("../../docs/web-limitations.md");
    for topic in ["CORS", "ASS", "Codecs", "Bibliothèque locale", "Taille du `.wasm`", "Dictionnaire JMdict"] {
        assert!(web.contains(topic), "web-limitations.md lacks `{topic}`");
    }
    let setup = read("../../docs/dev-setup.md");
    for cmd in ["rustup target add wasm32-unknown-unknown", "cargo install wasm-pack", "wasm-pack build crates/web --target web", "python3 -m http.server", "scripts/wasm-smoke-test.mjs"] {
        assert!(setup.contains(cmd), "dev-setup.md lacks `{cmd}`");
    }
    let arch = read("../../docs/architecture.md");
    assert!(arch.contains("Décision T7") && arch.contains("option B") && arch.contains("immersion-commands"));
    assert!(read("../../docs/release.md").contains("Itération 6 ne débloque pas la release"));
    for f in ["scripts/wasm-smoke-test.mjs", "scripts/wasm-browser-test.mjs", "web/check/index.html", "web/check/main.js", "web/storage-opfs.js", "crates/web/src/lib.rs"] {
        assert!(std::path::Path::new(&format!("{}/../../{f}", env!("CARGO_MANIFEST_DIR"))).exists(), "{f} is missing");
    }
    let ci = read("../../.github/workflows/immersion-e2e.yml");
    assert!(ci.contains("wasm-smoke:") && ci.contains("scripts/wasm-smoke-test.mjs") && ci.contains("-gt 204800"));
}

#[test]
fn iteration7_web_ui_docs_and_ci_are_in_place() {
    let lim = read("../../docs/web-limitations.md");
    for t in ["Safari n'est pas testé", "NoopCloudSync", "wasm-opt", "conversion avec perte", "immuable"] {
        assert!(lim.contains(t), "web-limitations.md lacks `{t}`");
    }
    let start = read("../../docs/web-getting-started.md");
    for img in ["discover", "sources", "player", "dictionary"] {
        assert!(start.contains(&format!("web/{img}.png")) && std::path::Path::new(&format!("{}/../../docs/web/{img}.png", env!("CARGO_MANIFEST_DIR"))).exists());
    }
    for f in ["web/app/app.js", "web/app/index.html", "web/tests/web-e2e.mjs", "web/tests/fixtures/test.webm", "scripts/build_web.mjs"] {
        assert!(std::path::Path::new(&format!("{}/../../{f}", env!("CARGO_MANIFEST_DIR"))).exists(), "{f} is missing");
    }
    let ci = read("../../.github/workflows/immersion-e2e.yml");
    assert!(ci.contains("web-e2e:") && ci.contains("firefox") && ci.contains("wasm-opt") && ci.contains("1572864"));
    assert!(ci.contains("web-e2e=${{ needs.web-e2e.result }}"), "web-e2e must be part of the required gate");
    assert!(read("../../docs/web-limitations.md").contains("C3"));
}

#[test]
fn the_player_subtitle_work_is_documented_and_has_its_tests() {
    let tasks = read("../../TASKS.md");
    for needle in ["## Décisions", "## Bloqué", "alass", "GPL-3.0", "Smoke test Windows"] {
        assert!(tasks.contains(needle), "TASKS.md must mention `{needle}`");
    }
    let arch = read("../../docs/architecture.md");
    for needle in ["subtitle_resync", "local_subtitles", "sub-delay", "alass", "video-health.js", "transcript.js", "Lecteur libmpv intégré", "FrameServer"] {
        assert!(arch.contains(needle), "docs/architecture.md must mention `{needle}`");
    }
    let smoke = read("../../docs/smoke-windows/README.md");
    assert!(smoke.contains("| 3f |"), "the Windows smoke test must cover HEVC shown in the window");
    assert!(smoke.contains("| 3c |") && smoke.contains("| 3d |") && smoke.contains("| 3e |"), "the Windows smoke test must cover local subtitles, the offset and the resynchronisation");
    for f in ["frontend/tests/e2e/player-local.mjs", "frontend/tests/subsync.test.mjs", "crates/native/src/resync.rs", "crates/native/src/subtitles_local.rs", "crates/native/src/frames.rs", "crates/native/tests/embedded_player.rs", "crates/immersion-mpv/tests/frames.rs"] {
        assert!(std::path::Path::new(&format!("{}/../../{f}", env!("CARGO_MANIFEST_DIR"))).exists(), "{f} is missing");
    }
    // the licence reason for not using alass must stay true: no GPL crate in the dependency tree of the application
    let lock = read("../../Cargo.lock");
    assert!(!lock.contains("name = \"alass-core\""), "alass-core is GPL-3.0 and the project is MIT");
}
