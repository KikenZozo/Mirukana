# Mise en place du poste de développement

```bash
# Rust stable (≥ 1.80) et la cible WebAssembly (garde-fou de portabilité, voir docs/architecture.md « Portabilité »)
rustup toolchain install stable
rustup target add wasm32-unknown-unknown

# Linux : bibliothèques Tauri (WebKitGTK) + outils de test
sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libayatana-appindicator3-dev librsvg2-dev patchelf \
  xvfb strace ffmpeg webkit2gtk-driver gstreamer1.0-plugins-good gstreamer1.0-libav \
  libmpv-dev    # lecteur mpv ; sans lui, les tests immersion-mpv se déclarent SKIPPED
cargo install tauri-driver --locked          # E2E
cargo install tauri-cli --version "^2" --locked   # cargo tauri (icônes, bundles, clés de mise à jour)
cargo install wasm-pack --locked                  # liaisons WebAssembly (itération 6)
```

## Commandes courantes (dans `immersion/`)
```bash
# Les builds de l'application REFUSENT de se faire sans clés injectées ; en développement on active explicitement les clés de dev :
cargo test   --workspace --features app-tauri/dev-keys
cargo clippy --workspace --all-targets --features app-tauri/dev-keys -- -D warnings
cargo build -p app-tauri --features custom-protocol,dev-keys

scripts/check_wasm_purity.sh                                   # core reste portable
cargo check -p immersion-core --target wasm32-unknown-unknown  # sans feature native
cargo build -p immersion-core --target wasm32-unknown-unknown --release   # test de fumée : produit immersion_core.wasm (sans bindings)
node --test frontend/tests/*.test.mjs                          # rendu de l'interface (sources, dictionnaire, accents, sous-titres, décalage…)
node frontend/tests/e2e/player-local.mjs                       # fichier local : sous-titres voisins, décalage, resynchronisation (Playwright + ffmpeg)
cargo test -p immersion-native --lib resync                    # resynchronisation (le test sur un vrai conteneur s'ignore sans ffmpeg)
scripts/test_build_keys.sh                                     # le build échoue sans clés
scripts/run_e2e_ci.sh                                          # E2E (xvfb + tauri-driver)
```
Ne pas ajouter `wasm-bindgen` / `wasm-pack` : c'est l'itération 6 (voir « Cible web »).

## WebAssembly (noyau en WASM, sans UI)
```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-pack --locked

# Build avec liaisons (profil de taille : opt-level "z", LTO, 1 unité de codegen) → crates/web/pkg/immersion_web_bg.wasm (≈ 1,4 Mio brut ; 0,98 Mio après wasm-opt)
CARGO_PROFILE_RELEASE_OPT_LEVEL=z CARGO_PROFILE_RELEASE_LTO=true CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  wasm-pack build crates/web --target web --release --out-dir pkg
# (sans les variables : profil release standard. `wasm-opt` est désactivé dans wasm-pack, build hermétique : on l'applique à part, ci-dessous)

node scripts/wasm-smoke-test.mjs        # Node.js, headless : addon, dictionnaire, licence, horloge, événements, HTTP, stockage
```
Le paquet s'appelle `immersion-web` (pas `immersion-core` : le noyau reste sans `wasm-bindgen`) ; `init_core(config)` et `invoke(command, json)` sont dans `pkg/immersion_web.js`.

### Page HTML minimale (navigateur)
```bash
# à la racine de immersion/ ; OPFS exige un contexte sécurisé : http://localhost ou http://127.0.0.1 conviennent
python3 -m http.server 8080            # ou : npx serve -l 8080 .
# puis ouvrir http://localhost:8080/web/check/index.html — la console et la page affichent les contrôles
```
Servie ainsi, la page exécute les vérifications **autonomes** (démarrage vide, dictionnaire, sauvegarde, persistance OPFS après `?phase=reload`). Les vérifications d'addon, de licence signée et de CORS ont besoin des serveurs factices de `scripts/wasm-browser-test.mjs`. Test automatisé complet (Chromium headless, rechargement de page, CORS) :
```bash
npm i -g playwright && npx playwright install chromium
NODE_PATH=$(npm root -g) node scripts/wasm-browser-test.mjs
```

### Interface web minimale (itération 7) et `wasm-opt`
```bash
# 1. wasm-opt : paquet npm `binaryen` (testé en 132). NE PAS utiliser binaryen 108 des dépôts apt : son .wasm casse à l'exécution (table externref).
#    NE PAS utiliser --all-features avec binaryen >= 120 : « compact imports » refusés par les navigateurs. Liste explicite de fonctionnalités :
npm install --no-save --prefix /tmp/bn binaryen@132.0.0
# 2. assemble web/dist/ (UI + adaptateur OPFS + .wasm optimisé + config.js). Dev : clé de licence de développement + bandeau rouge.
WASM_OPT=/tmp/bn/node_modules/.bin/wasm-opt node scripts/build_web.mjs --dev --opt
#    Release : IMMERSION_LICENSE_PUBLIC_KEY=<base64 32 octets> node scripts/build_web.mjs --opt   (échoue sans clé : jamais de clé de dev par défaut)
python3 -m http.server 8080 --directory web/dist       # puis http://localhost:8080/
# 3. tests de bout en bout (Playwright, Chromium et Firefox ; Firefox n'est testable qu'en CI ici)
npx playwright install chromium firefox
NODE_PATH=$(npm root -g) node web/tests/web-e2e.mjs chromium     # ou : firefox ; SHOTS_DIR=docs/web pour régénérer les captures
```
Mesures (CI : résumé du job `wasm-smoke`) : `.wasm` brut **1 433 100 octets** (1,37 Mio, après remplacement de `regex` par `regex-lite`), après `wasm-opt -Oz` **≈ 1 030 000 octets (0,98 Mio)** ; seuil imposé en CI : 1,5 Mio (1 572 864 octets).
Les deux répertoires OPFS : `immersion/` (données modifiables : addons, flashcards, statistiques, cache) et `immersion-dictionary/` (dictionnaire, écrit une fois à l'installation). Ils correspondent aux « URL de stockage » `storage` / `dictionaryStorage` de `init_core`.
