# Limites de la cible web

État : le noyau tourne en WebAssembly (`immersion-web`), vérifié en **Node.js** (`scripts/wasm-smoke-test.mjs`, 42 contrôles) **et** dans un **vrai navigateur**
(Chromium headless via Playwright, `scripts/wasm-browser-test.mjs`, 16 contrôles, OPFS + rechargement de page). Depuis l'itération 7, une **interface web minimale** existe (`web/app/`, voir `web-getting-started.md`), testée de bout en bout dans Chromium et Firefox (CI, `web/tests/web-e2e.mjs`).
Ce document liste ce que le web **ne pourra pas** faire, ou fera moins bien, et ce qui a été mesuré.

## 1. CORS — les addons doivent autoriser l'origine de l'application
Un navigateur n'autorise `fetch` vers un autre domaine que si la réponse porte `Access-Control-Allow-Origin` (et répond aux requêtes préliminaires). **Un addon qui ne le fait pas ne fonctionnera pas en web.**
* **Mesuré** (Chromium) : un addon sur une autre origine *sans* en-tête CORS ⇒ `fetch` échoue (`Failed to fetch`) ⇒ la couche de commandes renvoie `network error: … Failed to fetch` ; le *même* addon *avec* `Access-Control-Allow-Origin: *` s'installe normalement (`wasm-browser-test.mjs`).
* **Node.js n'a pas de CORS** : le test Node ne prouve rien sur ce point ; seul le test navigateur le fait.
* Le SDK d'addons (`addon-sdk`) répond avec CORS `*` ; un addon tiers non. Le projet **ne fournit pas de proxy** (C5) : pas de contournement côté serveur.
* L'UI traduit l'erreur en français et ajoute une piste prudente (« ou l'addon n'autorise pas l'accès depuis un navigateur (CORS) ») : le navigateur ne distingue pas CORS d'une panne réseau (erreur opaque).
* Contenu mixte : une page `https://` ne peut pas appeler un addon `http://` (hors `localhost`).

## 2. Sous-titres ASS — décision de l'itération 7 : conversion en WebVTT
`<video>` ne rend pas l'ASS/SSA. **Décision (T6)** : conversion **dans le noyau Rust** (`subtitles_to_vtt`, commande `subtitles_vtt`) plutôt que `libass-wasm` (≈ 1–2 Mo de WASM de plus, polices à embarquer, synchronisation à gérer ; incompatible avec la cible < 1,5 Mio).
* **Conservé** : le texte et le minutage (début/fin) de chaque réplique, les sauts de ligne (`\N`), les espaces insécables.
* **Perdu (conversion avec perte)** : styles, polices, couleurs, positions et alignements (`{\an8}`…), karaoké, effets, dessins vectoriels (`\p1`, ignorés). L'UI l'affiche : « styles ASS perdus : seuls le texte et le minutage sont conservés ». SRT et VTT passent sans perte.
* Les sous-titres sont ajoutés au `<video>` comme pistes `<track>` (blob WebVTT), ce qui permet les sous-titres bilingues (deux pistes).

## 3. Codecs vidéo
Le navigateur lit en pratique **H.264/AAC (MP4)**, VP9/AV1/Opus selon le navigateur ; **pas H.265/HEVC** partout (Safari oui, Chrome selon le matériel, Firefox non), ni les conteneurs exotiques (MKV multipistes, AVI). Conséquence : certaines sources d'addons (HEVC, MKV) **ne liront pas** en web ; l'UI devra le dire clairement (la liste des sources expose déjà la résolution et le codec lus dans le nom). `preservesPitch = false` : comportement différent selon le moteur (voir « Limites par plateforme »).

## 4. Bibliothèque locale
**Pas d'accès au système de fichiers en web** : le mode « bibliothèque locale » (parcours de dossiers, `asset://`) reste **desktop uniquement**. Le web utilise les addons ou un **fichier ponctuel** choisi par l'utilisateur (File API → `URL.createObjectURL`). La File System Access API (dossiers) n'existe que dans Chromium et demande une autorisation à chaque session : non retenue. **Aucune bibliothèque locale web n'est construite** (hors périmètre).

## 5. Taille du `.wasm` — mesurée (itération 7)
| Build | Taille |
|---|---|
| itération 6 : `opt-level = "z"`, LTO, `codegen-units = 1` | 2,21 Mio |
| + `regex` remplacé par `regex-lite` (même API, mêmes tests) | **1,37 Mio** (1 433 100 octets) |
| + **`wasm-opt -Oz`** (binaryen 132, appliqué dans le job CI `wasm-smoke` et par `build_web.mjs --opt`) | **≈ 0,98 Mio** (≈ 1 030 000 octets) |

La **cible < 1,5 Mio est atteinte** et imposée en CI (le job échoue au-delà de 1 572 864 octets). Pièges documentés : binaryen 108 (apt) produit un module qui échoue au chargement ; `--all-features` avec binaryen ≥ 120 produit des « compact imports » que les navigateurs refusent — on passe donc une liste de fonctionnalités explicite. Service en brotli/gzip recommandé (≈ 0,4 Mo transférés).

## 6. Dictionnaire JMdict
9,4 Mo en gzip, ≈ 100 Mo décompressé ; converti à l'installation en un document par terme (≈ 219 000). **Premier chargement long** (téléchargement + décompression + analyse + écriture : plusieurs secondes à dizaines de secondes selon l'appareil).
**Itération 7 (T1)** : le dictionnaire est **immuable** et vit dans son **propre répertoire OPFS** (`immersion-dictionary/`, collections `dict_entries`/`dict_terms`/`dict_meta`), distinct des données modifiables (`immersion/`). Il est écrit **une seule fois** à l'installation ; ajouter des flashcards ou modifier des statistiques ne réécrit plus ≈ 80 Mo. Test (Chromium, CI Chromium et Firefox) : installation de 219 330 entrées, 10 flashcards ajoutées, **taille et date de modification du fichier du dictionnaire inchangées**.
Reste à faire : installation en arrière-plan (Worker, l'UI se fige quelques secondes pendant l'installation), mise en cache de l'asset téléchargé, `navigator.storage.persist()` pour éviter l'éviction. L'installation reste **gratuite** et déclenchée **par l'utilisateur** (C1, C3).

## 7. Autres
* **Mises à jour** : pas de plugin updater (le navigateur se met à jour par déploiement).
* **Stockage** : quotas et éviction du navigateur ; l'export CSV/JSON gratuit des flashcards (C3) reste le filet de sécurité.
* **Navigateurs testés** : **Chromium** (testé localement et en CI) et **Firefox** (testé **en CI uniquement** : non installé dans l'environnement de développement, donc non exécuté localement). **Safari n'est pas testé et n'est pas pris en charge** : aucun Safari/WebKit n'est disponible dans notre CI ; OPFS (`createWritable`) et le comportement de `<video>` y restent à vérifier. Ne pas annoncer Safari comme compatible.
* **Pas de synchronisation cloud** : le web utilise `NoopCloudSync` comme le desktop ; les données restent dans le navigateur (OPFS). Aucune sync réelle n'est implémentée.
* **Pas de bibliothèque locale** (point 4) ; **sous-titres ASS convertis avec perte** (point 2).
* **C3** : l'export brut CSV/JSON, le dictionnaire (y compris son installation), la lecture et les sous-titres bilingues restent gratuits sur le web, y compris avec une licence expirée (`wasm-smoke-test.mjs`).
* **Licences** : la vérification Ed25519 est identique (hors-ligne, côté client) ; le jeton est conservé dans le stockage de l'application.
