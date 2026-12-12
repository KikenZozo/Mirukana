//! Separation rules: the application ships no addon and names none; the user installs addons from a URL they choose.
//! Hash sources are played by a local engine, but nothing the user reads (UI, terms, support text, user documentation)
//! talks about it, and no address of an addon is written anywhere in the code.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn files_in(dir: &str, ext: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(base: &Path, dir: &Path, ext: &[&str], out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                if !matches!(name.as_str(), "tests" | "node_modules" | "pkg" | "target" | "gen" | "dev-keys") {
                    walk(base, &p, ext, out);
                }
            } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| ext.contains(&x)) {
                out.push(p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    walk(&root(), &root().join(dir), ext, &mut out);
    out
}

/// Everything a user can read. The only technical identifiers allowed to contain the word are the two IPC command names.
fn user_facing() -> Vec<String> {
    let mut v: Vec<String> = ["README.md", "docs/CGU.md", "docs/web-getting-started.md", "docs/web-limitations.md", "docs/feature-gates.md"].iter().map(|s| s.to_string()).collect();
    v.extend(files_in("frontend", &["js", "html", "css"]));
    v.extend(files_in("web/app", &["js", "html", "css"]));
    v
}

#[test]
fn no_user_facing_text_names_an_addon_or_the_engine() {
    let files = user_facing();
    assert!(files.len() >= 8, "the scan must find the UI files: {files:?}");
    for f in files {
        let text = read(&f).to_lowercase().replace("play_torrent", "").replace("stop_torrent", "");
        for word in ["torrentio", "torrent"] {
            assert!(!text.contains(word), "{f} mentions `{word}`");
        }
    }
}

#[test]
fn no_addon_name_anywhere_in_the_repository_code_or_docs() {
    for dir in ["crates", "docs", "frontend", "web/app", "scripts"] {
        for f in files_in(dir, &["rs", "js", "html", "md", "py", "toml"]) {
            assert!(!read(&f).to_lowercase().contains("torrentio"), "{f} names a specific addon");
        }
    }
    assert!(!read("README.md").to_lowercase().contains("torrentio"));
}

#[test]
fn no_addon_url_is_hard_coded() {
    // an addon address is a `…/manifest.json` URL: the only ones allowed are the placeholder shown in the input field
    // and the project's own dictionary asset (which is not an addon)
    let re = |s: &str| {
        let mut found = Vec::new();
        let mut rest = s;
        while let Some(i) = rest.find("manifest.json") {
            let start = rest[..i].rfind(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '(' | '<')).map_or(0, |p| p + 1);
            found.push(rest[start..i + "manifest.json".len()].to_string());
            rest = &rest[i + "manifest.json".len()..];
        }
        found
    };
    let allowed = ["https://adresse-de-l-addon/manifest.json", "https://github.com/KikenZozo/mirukana/releases/download/dictionary/manifest.json"];
    for dir in ["crates", "frontend", "web/app", "scripts"] {
        for f in files_in(dir, &["rs", "js", "html", "py"]) {
            // a mock addon on the loopback interface (smoke tests) is a fixture, not an addon of the project
            let is_loopback = |u: &str| u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost");
            for url in re(&read(&f)).into_iter().filter(|u| u.starts_with("http") && !is_loopback(u)) {
                assert!(allowed.contains(&url.as_str()), "{f} hard-codes the address `{url}`");
            }
        }
    }
}

#[test]
fn the_addons_screen_is_a_single_add_by_url_field() {
    let ui = read("frontend/app.js");
    let start = ui.find("async function addons()").expect("addons screen");
    let end = ui[start..].find("// ---------- Soutenir").expect("next section") + start;
    let screen = &ui[start..end];
    assert_eq!(screen.matches("<input").count(), 1, "one input only");
    assert!(screen.contains("id=\"url\"") && screen.contains("https://adresse-de-l-addon/manifest.json"));
    assert!(!screen.contains("<select") && !screen.contains("data-preset") && !screen.contains("addon_install', { url: '"), "no pre-made list, no pre-filled address");
    assert!(screen.contains("Aucun n’est fourni ni recommandé"));
    assert!(screen.contains("addon_install', { url: val('url') }"), "the address comes from what the user typed");
}

#[test]
fn the_support_sentence_is_still_shown_at_purchase_and_in_the_terms() {
    let sentence = "Vous soutenez l'application et son développement. Vous n'achetez pas de contenu.";
    assert!(read("docs/CGU.md").contains(sentence));
    assert!(read("README.md").contains("Vous soutenez l'application et son développement. Vous n'achetez pas de contenu."));
    assert!(read("frontend/app.js").contains("st.support_notice.fr"), "the support page prints the notice");
}
