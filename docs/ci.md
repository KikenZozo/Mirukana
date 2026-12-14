# CI et tests end-to-end

## Ce qui tourne
`.github/workflows/immersion-e2e.yml` (sur chaque PR touchant `immersion/`) :
1. `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings` ;
2. `node --test frontend/tests/sources.test.mjs` (rendu des sources, dont les `infoHash` grisées sur le web et actives sur le desktop) ;
3. build du binaire Tauri (`--features custom-protocol`) ;
4. **E2E Linux** : `scripts/run_e2e_ci.sh` sous `xvfb`.

Pour que « bloquer le merge s'il échoue » soit effectif : Settings → Branches → règle de protection sur `main` →
*Require status checks* → cocher **Immersion — tests & E2E / linux**. (Réglage de dépôt : je ne peux pas le faire.)

## Scénario E2E (`scripts/smoke_linux.py E`)
Binaire réel piloté en WebDriver (`tauri-driver` → `WebKitWebDriver`) :
premier lancement sans requête (bibliothèque vide, aucun addon, Découvrir attend un clic) → ajout de l'addon
`hello_world` par URL → installation du dictionnaire en un clic (serveur factice) → lecture d'une vidéo avec
sous-titres bilingues → clic dictionnaire, mot sauvegardé, analyse grammaticale verrouillée sans licence → licence
Supporter (`licensectl`) → fonctions avancées débloquées → licence mensuelle expirée → verrouillées, base intacte.
AniList et le serveur de dictionnaire sont des **mocks locaux** (`scripts/mock_services.py`, variables
`IMMERSION_ANILIST_ENDPOINT`, `IMMERSION_ID_MAP_ENDPOINT` et `IMMERSION_DICT_MANIFEST_URL`) : le test n'a besoin d'aucun réseau externe.
L'audit C1 : `strace -e connect` — tout `connect` vers une adresse non loopback fait échouer le job.

## Rendre le check « required » (action manuelle, GitHub → Settings → Branches)
Le workflow `immersion-e2e.yml` s'exécute sur **toutes** les PR (plus de filtre de chemins au niveau du workflow) et expose **un seul** check à rendre obligatoire :
**« Immersion — required »**. Pattern « skipped-accepted » (option B) :

```
changes ─┬─> linux      (si immersion/ ou ses workflows ont changé)
         ├─> check-wasm (idem)
         ├─> wasm-smoke (idem)
         └─────────────> required   (if: always() ; vert si changes/linux/check-wasm sont success OU skipped ; rouge si l'un échoue ou est annulé)
```
* PR qui touche `immersion/**` : `linux` (tests, clippy, garde des clés, E2E) et `check-wasm` tournent ; `required` est vert seulement s'ils réussissent.
* PR qui ne touche pas `immersion/` : `linux` et `check-wasm` sont *skipped* ; `required` est vert (le check n'est jamais « en attente »).
* Étapes : Settings → Branches → règle/ruleset sur `main` → *Require status checks to pass* → ajouter **Immersion — required** (le nom apparaît après un premier run).
  Ne **pas** ajouter `linux` / `check-wasm` directement (ils peuvent être *skipped*), ni `windows-build` tant qu'il n'a pas réussi une fois.
* Je n'ai pas modifié la protection de `main` (réglage de dépôt réservé au propriétaire).

## Job `wasm-smoke`
`wasm-pack build crates/web --target web --release` (profil de taille), vérification que le `.wasm` pèse **> 200 Kio**, puis `scripts/wasm-smoke-test.mjs` (Node.js) et
`scripts/wasm-browser-test.mjs` (Chromium headless via Playwright : OPFS, rechargement, CORS). Il fait partie des jobs dont dépend le check « Immersion — required ».

## Job `check-wasm`
`scripts/check_wasm_purity.sh` (dépendances interdites — directes **et** transitives —, API interdites dans les sources, build wasm32), puis `cargo check` wasm32 des crates portables
(avec le profil `wasm-release`) et le test de fumée `cargo build -p immersion-core --target wasm32-unknown-unknown --release` qui doit produire `immersion_core.wasm`.
Échoue dès qu'une dépendance non portable entre dans `core`.

## Lancer en local
```bash
sudo apt-get install xvfb strace ffmpeg webkit2gtk-driver gstreamer1.0-plugins-good gstreamer1.0-libav
cargo install tauri-driver --locked
cd immersion
cargo build -p app-tauri --features custom-protocol,dev-keys
cargo build -p licensing --bin licensectl -p addon-sdk --example hello_world
scripts/run_e2e_ci.sh
```

## Déboguer un échec
* Artefacts du job (`e2e-linux`) : `smoke.log` (chaque contrôle PASS/FAIL), captures `*.png` de chaque étape,
  `net.strace` (connexions), `driver.log`, `addon.log`.
* Rejouer une étape : ouvrir le `.png` correspondant ; la ligne `FAIL` indique le texte attendu.
* Un écran blanc = binaire construit sans `--features custom-protocol`.
* Le test de lecture a besoin des plugins GStreamer (`plugins-good`, `libav`).

## Ajouter un scénario
Dans `scripts/smoke_linux.py` : ajouter des appels à `check(nom, condition)` dans `run_E` (ou une fonction
appelée par lui). Helpers : `s.nav(vue)`, `s.click(css)`, `s.type(css, texte)`, `s.text()`, `s.js(script)`,
`s.invoke(commande, args)`, `s.shot(nom)`, `s.wait(js, timeout)`.

## Windows et macOS E2E : statut
* **Windows : non exécuté.** Le job `windows-build` (self-hosted) est en `workflow_dispatch` uniquement : il
  compile et teste mais **n'exécute pas encore l'E2E** (il faudrait `msedgedriver` correspondant à WebView2,
  et porter les scripts shell en PowerShell/Python). À faire sur une vraie machine, puis passer en check obligatoire.
* **macOS : aucun support WebDriver pour WKWebView** avec tauri-driver (limitation connue de Tauri) : pas d'E2E
  macOS possible avec cet outil ; seuls build + tests unitaires pourront y tourner.
