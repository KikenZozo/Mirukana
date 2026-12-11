# Architecture

```
frontend/ (HTML+JS, no build)  ──IPC: small JSON──▶  crates/app-tauri (thin commands)
                                                          │
                                                          ▼
                                                   crates/core (immersion-core)
        anilist (GraphQL + SQLite TTL cache) · addons (install/health) · library (local scan)
        study (subtitles, bilingual) · dictionary (optional import) · startup (offline boot)
                         │                                        │
                         ▼                                        ▼
               crates/addon-protocol                     crates/licensing
        manifest · client · aggregate · health      Ed25519 tokens · store · FeatureGate
                         ▲
               crates/addon-sdk (build an addon in Rust)
```

## Invariants and where they are enforced
| | Invariant | Enforcement |
|---|---|---|
| C1 | Nothing shipped/preinstalled/recommended; no indexer | first-run test: zero addons, zero network requests |
| C2 | Neutral client | docs/CGU, no scraping code |
| C3 | Core features never gated | `CORE_FEATURES` + tests: expired/absent licence keeps them |
| C4 | Support text | `SUPPORT_NOTICE_*` shown on the Support screen, in CGU |
| C5 | No telemetry, no remote proxy | none exists; the client talks to addons directly |
| — | Six Supporter features, each with a locked state | `docs/feature-gates.md`, `core/tests/supporter_features.rs` |
| — | No video over IPC | `crates/core/tests/ipc_audit.rs` scans every command; `ipc_guard` caps answers at 1 MiB |

Video: local files via Tauri's asset protocol (scope extended only for folders the user picks);
addon streams via the addon's own URL straight into `<video>`.

## Lecteur vidéo
**Deux lecteurs, un seul contrat : le lecteur reçoit une adresse ou un chemin et ne passe jamais par l'IPC.**
Par défaut la vidéo se lit **dans la fenêtre de l'application** (lecteur `<video>` de la webview, n° 2 ci-dessous) : l'image, les sous-titres
cliquables, le dictionnaire (une carte par-dessus l'image, y compris en plein écran) et les commandes forment une seule surface, comme un service de
streaming. libmpv (n° 1) n'est **plus** le premier choix : il sert de secours quand la webview ne sait pas décoder le fichier. Il se présente alors sous deux
formes : **intégré** (voir « Lecteur libmpv intégré » ci-dessous : l'image reste dans la fenêtre, avec les sous-titres cliquables) ou, sans libmpv intégrable,
en **fenêtre séparée** (« Ouvrir dans mpv »).

1. **libmpv (application de bureau, si libmpv est installé)** — crate `immersion-mpv`. mpv lit tout (MKV, HEVC, AV1, ASS complet via libass,
   toutes les pistes audio et de sous-titres, y compris **intégrées**). Il dessine dans **sa propre fenêtre native** (pas d'incrustation dans la
   webview : dépendante de la plateforme et fragile). La page reste la fenêtre d'étude : elle reçoit l'état de lecture et le **texte de la ligne de
   sous-titres en cours** (`sub-text`, `secondary-sub-text`) par l'événement Tauri `mpv`, ce qui garde le clic-dictionnaire, la traduction,
   l'analyse et Anki, et pilote mpv par `mpv_control` (pause, saut, vitesse, boucle A-B native, pistes, ajout d'un fichier de sous-titres).
   La traduction automatique est aussi dessinée **par mpv sur la vidéo** (`osd-overlay`).
   * libmpv est chargé avec `dlopen` à l'exécution (pas de lien à la compilation) : sans libmpv l'application démarre normalement
     (`mpv_available` répond pourquoi) et utilise le lecteur 2. Aucune configuration ni aucun script de l'utilisateur ne sont chargés (`config=no`,
     `load-scripts=no`, `ytdl=no`) : même comportement partout.
   * `mpv_open` n'accepte qu'un **fichier existant** ou une adresse **http(s)** : la chaîne vient de la page, `file:`, `edl:`, `ytdl:`, `lavf:`
     etc. sont refusés. `mpv_control` est une énumération d'actions aux arguments vérifiés, jamais une commande mpv libre.
   * **libmpv selon la plateforme** : le chargeur cherche d'abord à côté de l'exécutable (et dans `resources/`, `libmpv/`), puis dans les
     chemins du système (`immersion_mpv::add_search_dir`).
     * **Windows : embarqué** dans l'installateur (`libmpv-2.dll`, build **LGPL** de shinchiro/mpv-winbuild-cmake, récupéré par
       `scripts/fetch_libmpv_windows.ps1` ; le script refuse un build GPL). Une notice (`LIBMPV-NOTICE.txt`) l'accompagne ; la DLL peut être remplacée.
       En CI, les tests `immersion-mpv` tournent avec cette DLL **sur Windows**, puis l'installateur NSIS est installé et on vérifie que la DLL s'y trouve.
     * **Linux** : les paquets `.deb` (`libmpv2`) et `.rpm` (`mpv-libs`) **déclarent la dépendance** (installée automatiquement par apt/dnf) ;
       l'**AppImage n'embarque pas libmpv** (installer `libmpv2` soi-même, sinon repli sur `<video>`).
     * **macOS : non embarqué** (`brew install mpv`) ; **jamais testé**. Embarquer libmpv et ses dépendances (dylibbundler, signature) reste à faire.
   * Test : `crates/immersion-mpv/tests/headless.rs` fait tourner le **vrai libmpv** (sans fenêtre ni son) sur un MKV de 17 Ko avec ASS et SRT
     intégrés ; `crates/immersion-torrent/tests/mpv_stream.rs` joue ce MKV **à travers le moteur local** (pair → HTTP avec Range → mpv → texte ASS).
     Les tests se déclarent « SKIPPED » si libmpv est absent.
2. **`<video>` de la webview (repli, et version web)** : WebKitGTK/WebView2/WKWebView. Limites : ASS affiché en texte seulement, codecs selon la
   webview (un MKV/HEVC n'est pas lisible partout), pas de piste intégrée sélectionnable. Les sous-titres sont affichés par l'application
   (SRT/VTT/ASS analysés dans `core`, rendus en HTML) : clic dictionnaire, affichage bilingue.

*Limites des tests.* Aucune écoute ni aucun rendu vidéo réel n'a été vérifié ici (mpv sans fenêtre, Chromium sans carte graphique) ; la fenêtre mpv
n'a donc pas été vue. La page est testée dans Chromium avec un faux shell (`frontend/tests/e2e/player-mpv.mjs`).

## Sous-titres locaux, décalage et resynchronisation

Tout ce qui suit s'exécute **sans réseau**, sur le fichier que l'utilisateur a choisi.

* **Fichiers voisins** (`immersion-native::subtitles_local`, commandes Tauri `local_subtitles` / `local_subtitle_read`) : les `.srt/.ass/.ssa/.vtt` du dossier de
  la vidéo dont le nom commence par celui de la vidéo (ou le seul fichier d'un dossier à une seule vidéo), japonais d'abord (langue lue dans le nom : `.ja`, `.jpn`,
  `[JP]`…). Lecture limitée au **même dossier** (pas de `/`, `..`, extension vérifiée, 5 Mio), décodage UTF-8 / UTF-16 / Shift-JIS. La page choisit seule le premier
  fichier japonais ; `subtitles_parse` (couche de commandes) accepte `text` et `secondaryText` pour le double sous-titre.
* **Décalage manuel** (`frontend/subsync.js`) : ±0,1 s par boutons ou touches Z/X ; dans la page il décale les cues, sous mpv il envoie `sub-delay`.
* **Resynchronisation** (`immersion-native::resync`, commande `subtitle_resync`) : `ffmpeg` (dans le `PATH`, non embarqué) extrait la piste audio en mono 8 kHz
  filtrée voix, **sur sa sortie standard** (rien n'est écrit sur disque) ; un détecteur d'énergie en fait un signal de parole ; le décalage qui l'accorde le mieux au
  signal des cues est cherché par corrélation croisée normalisée (±180 s, grossier à 100 ms puis fin à 20 ms) ; sur une vidéo de plus de 10 minutes il est mesuré aussi
  sur le premier et le dernier tiers, d'où une **dérive linéaire** corrigée si elle dépasse 0,25 s. Si aucun décalage ne ressort nettement (corrélation < 0,12 ou
  marge < 0,04 sur le meilleur décalage sans rapport) la commande **refuse** avec un message et rien n'est déplacé. La réponse tient en cinq nombres
  (`offset`, `drift`, `t0`, `t1`, `score`) : jamais d'audio dans l'IPC.
* **Pourquoi pas `alass`** : `alass-core` est sous GPL-3.0, le projet est MIT (et la libmpv embarquée est choisie LGPL pour la même raison). Cette version ne trouve
  ni coupure ni publicité retirée au milieu du film ; voir `TASKS.md`.

## Lecteur libmpv intégré (HEVC, 10 bits, MKV… dans la fenêtre)

Objectif : l'image de ces fichiers **dans la fenêtre**, avec les sous-titres cliquables, le transcript et le dictionnaire par-dessus, comme l'ancienne version egui
(qui dessinait libmpv en OpenGL dans sa fenêtre). Trois approches ont été comparées (voir `TASKS.md`) ; retenue : **rendu logiciel libmpv → JPEG → `<img>`**.

* `crates/immersion-mpv` : avec `Options.embedded`, mpv démarre en `vo=libmpv` (pas de fenêtre), `hwdec=auto-copy-safe`, `sub-visibility=no` (la page dessine le texte).
  `Mpv::start_frames(largeur, hauteur, rappel)` crée un contexte de rendu **logiciel** (`mpv_render_context_create`, API « sw », format `rgb0`) et un fil `mpv-frames` qui
  rend dans un tampon mémoire à chaque nouvelle image ; `Mpv::resize` suit la taille de la zone d'image, `Mpv::resend` renvoie l'image courante (vidéo en pause).
* `crates/native/src/frames.rs` : `FrameServer`, serveur HTTP **local** (`127.0.0.1`, port aléatoire, jeton aléatoire dans l'adresse, 4 clients au plus, 404 pour tout autre
  chemin) qui sert un flux `multipart/x-mixed-replace` de JPEG (qualité 80, encodés seulement si un client est connecté). Ce n'est **pas** l'IPC : aucune image ne passe par
  les commandes Tauri (test `ipc_audit`), et ce n'est pas un proxy du flux vidéo (C5). La CSP autorise `img-src http://127.0.0.1:*`.
* `mpv_open` accepte `embedded {width,height}` et répond `{ok, frame_url}` ; `mpv_control` gagne `resize` et `volume` (arguments bornés).
* Page (`frontend/app.js`, `frontend/mpv.js`) : une `<img id="vframe">` remplace `<video>` ; le même lecteur de page pilote libmpv (pause, saut, vitesse, boucle A-B, pistes).
  Les sous-titres du dossier voisin, le transcript, le décalage et la resynchronisation fonctionnent comme avec `<video>` (cues de la page). Les pistes **incrustées** du MKV
  ne donnent que la **réplique en cours** (`sub-text`), pas de transcript.
* **Limites connues** : les styles ASS ne sont pas rendus (la page dessine le texte, les signes à l'écran ne s'affichent pas) ; coût CPU d'un rendu logiciel + JPEG
  (image plafonnée à 1600×900) ; la fluidité d'un 1080p HEVC 10 bits n'est **pas mesurée**. Testé avec le vrai libmpv sous Linux (`crates/immersion-mpv/tests/frames.rs`,
  `crates/native/tests/embedded_player.rs`, fixture `hevc10.mkv`) et la page avec un faux shell (`frontend/tests/e2e/player-local.mjs`) ; **pas testé sous Windows/macOS ni dans WebView2**.

## Vidéo sans image et transcript

* **Son sans image** : quand la WebView décode l'audio mais pas le codec vidéo (HEVC/H.265, 10 bits sans extension système), l'élément `<video>` ne lève **aucune**
  erreur et reste noir. `frontend/video-health.js` le détecte (métadonnées lues sans piste vidéo décodable, ou aucune image décodée après quelques secondes de lecture),
  coupe le son et affiche le choix : ouvrir avec l'image dans mpv, ou une autre source. Le codec lui-même n'est pas lisible depuis la page : le message dit ce qui est probable.
  Quand libmpv est disponible, la page **bascule d'elle-même** sur le lecteur libmpv intégré (ci-dessous) ; sinon elle dit pourquoi et propose une autre source.
* **Transcript** (`frontend/transcript.js`) : liste des répliques à droite de l'image (heure, texte, 2ᵉ langue), réplique en cours surlignée et suivie, clic = saut,
  recherche ; boutons et touches précédente (A), répéter (S), suivante (D), transcript (T).

## Sous-titres en ligne (Jimaku, miroir ajatt)

Bouton « Sous-titres en ligne… » du lecteur (jamais en arrière-plan ; seuls le titre et le numéro d'épisode partent). `crates/core/src/subsources.rs` :
* **jimaku.cc** : API REST documentée (`/api/openapi.json`) ; **clé d'API personnelle obligatoire** (Réglages → Sous-titres en ligne), stockée
  localement, jamais renvoyée à la page, **envoyée uniquement à jimaku.cc**. Recherche par identifiant AniList (repli : titre exact), puis
  `/entries/{id}/files?episode=N`. Les liens de téléchargement hors de jimaku.cc et les archives sont écartés.
  *Vérifié : le contrat OpenAPI et la réponse 401 sans clé ; **non vérifié avec une vraie clé** (aucune ici) — un test réel est prêt :
  `JIMAKU_API_KEY=… cargo test -p immersion-native --test commands -- --ignored live_subtitle`.*
* **subtitles.ajatt.top** (miroir de kitsunekko, sans clé) : catalogue statique (index ~3,6 Mo, gardé 7 jours) ; pas d'identifiant AniList, donc
  recherche par titre : correspondance exacte d'abord, sinon « contient » — ce qui peut être une autre saison, d'où le **nom de l'entrée affiché à côté
  de chaque fichier**. L'épisode est lu dans le nom du fichier. *Vérifié en réel* (index, entrée, fichier téléchargé et analysé).
* Chaque fournisseur rend sa propre note (`needs_key`, `bad_key`, `rate_limited`, `error`) : l'un en panne ne masque pas l'autre.
* Les fichiers rejoignent la liste des sous-titres japonais ; avec mpv, ils sont écrits dans le cache puis ajoutés comme pistes.
* Points d'accès : `IMMERSION_JIMAKU_ENDPOINT`, `IMMERSION_AJATT_ENDPOINT` (tests hermétiques).

*Pas d'octets vidéo dans l'IPC (CA7).* Fichier local : le webview lit `asset://` (protocole
d'assets Tauri, portée étendue seulement aux dossiers choisis par l'utilisateur). Flux d'addon :
le webview lit directement l'URL de l'addon. Les commandes IPC ne renvoient que du JSON ; le test
`ipc_audit` refuse tout `Vec<u8>`/`Bytes` dans leurs signatures et `ipc_guard` borne les réponses à 1 Mio.

## Sources `infoHash` dans l'interface
Une source qui n'a pas d'URL mais un `infoHash` valide (40 caractères hexadécimaux) + `fileIdx` optionnel est
**toujours affichée** (jamais retirée, y compris quand des filtres masquent d'autres lignes). Son état dépend de l'hôte :

| Hôte | Rendu | Au clic |
|---|---|---|
| **Desktop (Tauri)** | normal (`<div class="panel source engine">`, bouton actif, `data-play`) | `openSource` (`frontend/app.js`) appelle la commande native `play_torrent(infoHash, fileIdx)`, affiche « Recherche de la source… » sur la ligne, puis passe l'URL reçue au lecteur. Un échec reste affiché sur la ligne. |
| **Web (wasm)** | grisée, bouton `disabled`, `aria-disabled`, sans gestionnaire, libellé « Source lisible uniquement dans l'application de bureau » | rien (le bouton est désactivé) |

* Un `infoHash` mal formé, ou une source sans URL ni hash, est grisé(e) avec « Source sans adresse lisible » sur tous les hôtes.
* Aucun échec silencieux : pas de ligne qui disparaît, pas de clic sans effet.

Implémentation : `core::stream_filters::source_view` (champ `engine` de chaque vue), `frontend/sources.js`
(rendu pur, option `engine`), `frontend/app.js` (`openSource`). Tests : `info_hash_sources_are_listed_disabled_and_explained`
(Rust), `frontend/tests/sources.test.mjs` (`node --test frontend/tests/sources.test.mjs`).

### Moteur local (`immersion-torrent`)
* **Où** : crate `crates/immersion-torrent` (moteur `librqbit` 8.x, sans OpenSSL : `rust-tls`). Il n'est **pas** dans
  `immersion-commands` (qui doit rester portable vers wasm : ni tokio, ni sockets) : la commande `play_torrent` vit dans
  `app-tauri` (`commands.rs`), comme les autres commandes natives.
* **Réseau (C1)** : rien ne démarre au lancement. La session (DHT, pairs) est créée par le **premier** `play_torrent`, donc par un clic
  de l'utilisateur ; `Shared.torrents` est un `OnceCell` vide jusque-là. Rien n'est écrit hors du dossier de données
  (`app_cache_dir()/sources`) : ni persistance de session, ni état DHT.
* **Flux** : `play_torrent` valide l'`infoHash` (40 hex) et filtre les trackers du champ `sources` de l'addon (`trackers_from_sources` : `tracker:` seulement, `udp`/`http`/`https`, hôte public, 12 max) ; il construit lui-même `magnet:?xt=urn:btih:…&tr=…` (valeurs encodées), donc un addon ne peut pas
  injecter d'autres paramètres ni faire contacter une adresse locale, ajoute la source **en pause** (résolution des métadonnées, 60 s max), choisit le fichier
  (`fileIdx`, sinon le plus gros), ne télécharge **que ce fichier** (`only_files`), démarre, et répond `{"url": "http://127.0.0.1:<port>/torrents/<hash>/stream/<n>"}`.
  Le lecteur lit cette URL : aucun octet vidéo ne passe par l'IPC (CA7) et rien n'est relayé (l'application ne proxifie pas un flux d'addon).
* **Serveur local** (`immersion-torrent/src/server.rs`) : boucle locale uniquement, port libre choisi par l'OS, **une seule route en lecture**
  (rien ne peut être ajouté, mis en pause ni supprimé par HTTP), requêtes dont l'en-tête `Host` n'est pas `127.0.0.1:<port>`/`localhost:<port>`
  refusées (DNS rebinding). `Range` : `bytes=a-b`, `bytes=a-`, `bytes=-n`, 206 + `Content-Range`, 416 hors du fichier, `HEAD`.
  Le serveur HTTP intégré à `librqbit` n'est volontairement **pas** utilisé : sa route de streaming ne comprend que `bytes=N-` et répond
  `200` + fichier entier à `bytes=0-1`, la sonde de WebKit (WebKitGTK, WKWebView).
* **Disque — rien ne reste** : les pièces d'une source sont écrites dans `app_cache_dir()/sources` **seulement le temps de la lecture**
  (le fichier choisi, et lui seul, s'y accumule au fil du visionnage ; c'est ce qui permet d'avancer et de reculer).
  Elles sont supprimées : (1) quand l'utilisateur quitte le lecteur (bouton Retour, autre écran, changement de profil, fermeture de la
  fenêtre) → commande `stop_torrent` ; (2) quand il ouvre une autre source, une fois la nouvelle prête (`retain_only` : une seule source
  sur le disque à la fois) ; (3) **au lancement de l'application**, pour tout reste d'une exécution précédente (plantage, arrêt forcé) :
  `clear_dir` vide ce dossier (sans suivre les liens symboliques), disque local uniquement, aucun réseau. Pendant la lecture, l'espace
  utilisé peut atteindre la taille du fichier lu (un épisode) ; il n'y a pas de plafond ni de tampon circulaire.
* **Tests** (hors ligne, sans Internet) : `cargo test -p immersion-torrent` — un pair `librqbit` en boucle locale sert un torrent de deux fichiers ;
  on vérifie magnet → métadonnées → fichier → 200 / 206 / 416 / HEAD / Host refusé, et la chaîne complète depuis un addon mock
  (`tests/addon_chain.rs`). L'analyse des réponses d'addon est testée dans `crates/addon-protocol/tests/hash_sources.rs`.
* **Non vérifié** par ces tests : la lecture dans les webviews réelles (WebKitGTK, WKWebView, WebView2), et un vrai essaim public.

## Du titre à l'épisode : identifiants, épisodes, seeders

L'utilisateur cherche un titre (AniList), choisit un **épisode** (absent pour un film : `format = MOVIE` ou un seul épisode)
puis appuie sur « Regarder ». C'est seulement alors que l'application interroge les addons.

* **Identifiants** (`crates/core/src/idmap.rs`) : les addons de la famille Stremio répondent à `kitsu:<id>:<épisode>` ou `tt…`, pas à
  un identifiant AniList. La correspondance AniList → Kitsu vient du point d'accès public `mappings` de Kitsu (service de métadonnées, pas un
  addon), n'est demandée qu'au clic sur « Regarder », puis **mémorisée** dans la collection `idmap`. Chaque addon est interrogé **une seule fois**,
  avec le premier identifiant que son manifeste déclare comprendre (`kitsu:…` d'abord, puis `anilist:…`). Sans correspondance (titre inconnu ou
  service injoignable), l'identifiant AniList est tout de même envoyé et l'interface l'indique (`id_mapping` : `ok` / `unknown` / `unavailable: …`).
  Le point d'accès se règle par `IMMERSION_ID_MAP_ENDPOINT` (tests hermétiques, miroirs). *Non vérifié sur le service réel depuis l'environnement de
  développement (hôte non autorisé) : la forme JSON:API est testée avec des mocks.*
* **Seeders et taille** : `Stream.seeders` est un indice optionnel du protocole ; à défaut, `stream_filters` lit le nombre dans le titre
  (`👤 12`, `12 seeders`, `S:12`) et la taille (`1.4 GB`). Le tri par défaut est résolution → seeders → taille ; le tri « seeders » est une option du
  panneau de filtres (Supporter, comme les autres tris et filtres). Une source à 0 seeder est affichée avec un avertissement, jamais masquée.
* **Sous-titres** : `anime_subtitles` reçoit le même épisode ; la première piste japonaise est choisie d'office (l'option vide signifie « aucune »).

## Dictionnaire multilingue

L'importeur (`dict_install.rs`) conserve les définitions **par langue** (`{"l":{"eng":[…],"fre":[…]}}` pour chaque sens) ; l'ancien format
(`{"glosses":[…]}`) reste lisible et vaut anglais. La langue affichée se choisit **à l'usage** (par profil, `dict_langs_get/set`, sélecteur dans le
panneau du dictionnaire et dans la fenêtre de définition), **sens par sens** : langue choisie, puis anglais, puis n'importe quelle autre. JMdict
est bien plus complet en anglais : un sens sans définition française garde donc sa définition anglaise, et `DictEntry.langs` dit lesquelles ont servi.
Le jeu publié doit être construit avec `scripts/build_dictionary_release.py` sur le fichier **multilingue** (`jmdict-all`) ; une installation plus
ancienne (anglais seul) se voit proposer la mise à jour dès que le manifeste annonce des langues qu'elle n'a pas.

## Dictionnaire v2 (format 2) : entrées, désinflexion, segmentation, accents

* **Stockage** : `dict_entries` (clé = id JMdict, valeur = JSON compact `{k:[forme],r:[forme],s:[sens]}` ; une forme porte texte, « courant », étiquettes,
  restriction à des kanji et chute d'accent ; un sens porte POS, champs, sens, renvois et définitions par langue) et `dict_terms` (clé = graphie ou
  lecture, valeur = ids classés, 30 au plus : courant, forme principale, `uk`, graphies rares rétrogradées). `dict_meta/info` porte `format` (2) et
  `pitch`. Une installation de l'ancien format se lit comme format 1 : `dictionary_lookup` répond `outdated: true` et l'interface propose la mise à jour.
* **Désinflexion** (`core::deinflect`) : table de règles générée depuis les rangées de kana, recherche en largeur (profondeur 9) ; couvre la forme polie,
  négation, passé, te, tara/tari/ba, volitive, impérative, potentielle, passive, causative, causative-passive, -tai, -sou, -sugiru, -yasui/-nikui,
  ている et auxiliaires (しまう, おく, みる, いく, くる, あげる, くれる, もらう), contractions (ちゃう, とく, てる), adjectifs, する/来る, 行く, ある.
  Chaque candidat garde sa chaîne d'étiquettes et n'est accepté que si l'entrée a la bonne catégorie grammaticale.
* **Segmentation** (`Dictionary::lookup`/`segment`) : à chaque position on cherche toutes les portées (jusqu'à 14 caractères) dont le texte, ou sa forme de
  dictionnaire, existe ; une **programmation dynamique** choisit le découpage de score maximal (longueur², bonus « courant », pénalités pour expressions
  figées, kana isolés, flexions de kana pur, bonus pour les vraies particules, suites de katakana inconnues d'un seul tenant). Cliquer **n'importe quel
  caractère** d'un mot (新幹線) donne le mot entier ; les portées concurrentes sont proposées en « alternatives ». `grammar::analyze` utilise la même coupe.
* **Accents de hauteur** : fusionnés à la construction depuis Kanjium (`accents.txt`, CC BY-SA 4.0 ; la source figure dans `ATTRIBUTION`), par
  (kanji, lecture) puis, pour les mots écrits en kana, par lecture. Le constructeur échoue sous 50 000 paires ou 30 % de couverture des mots courants.
  L'interface (`frontend/pitch.js`) trace la courbe par mores.
* **Publication** : `immersion-dictionary.yml` construit l'asset, exécute les tests sur données réelles (`#[ignore]`, `DICT_ASSET=… EXPECT_PITCH=1`) et
  n'écrit la release publique `dictionary` que si l'entrée `publish` vaut `true` (essai à blanc par défaut : l'asset reste attaché à l'exécution).

## Traduction de la phrase (overlay)

Un petit calque translucide (activable/désactivable, mémorisé par profil) affiche la traduction de la phrase en cours. Sources, dans l'ordre :
1. la **piste de sous-titres d'une 2ᵉ langue** choisie dans le lecteur : hors ligne, écrite par une personne, jamais remplacée ;
2. à défaut, la **traduction automatique** (`crates/core/src/translate.rs`, MyMemory, sans clé) — **uniquement après un accord explicite** qui
   nomme le service et ce qui lui est envoyé (le texte de la phrase, rien d'autre). Mode manuel (un clic par phrase) ou automatique (case
   à cocher). Chaque traduction est gardée localement (collection `translations`) : une phrase n'est jamais envoyée deux fois. Le serveur refuse
   `translate_sentence` sans accord, même si l'interface le demandait. Limites du service : 500 octets par requête et un quota quotidien ; le
   message de quota que MyMemory renvoie *à la place* de la traduction est détecté et affiché comme une erreur. Point d'accès : `IMMERSION_TRANSLATE_ENDPOINT`.

Le calque est dessiné dans la fenêtre : en plein écran natif de la vidéo (contrôles du navigateur), il n'est pas visible.

## Portabilité de `core` (préparation du web)
Objectif : que `core` tourne un jour en WebAssembly. **Rien n'est construit pour le web** (ni `wasm-bindgen`, ni `wasm-pack`, ni UI navigateur) ;
`core` est **réellement portable** et un garde-fou CI l'empêche de régresser.

### Crates
| Crate | Rôle | Dépend de |
|---|---|---|
| `immersion-platform` | **Traits** de frontière + types ; feature `native` = implémentations natives (SQLite, reqwest, horloge) ; feature `wasm` (alias `wasm-net`) = implémentations web (`wasm32` seulement) | async-trait, serde_json, thiserror (+ rusqlite, reqwest, tokio avec `native` ; js-sys, wasm-bindgen avec `wasm`) |
| `addon-protocol` | Types du protocole + client/agrégation/santé **au-dessus des traits** (`HttpClient`, `Clock`) | platform, futures (sans exécuteur) |
| `licensing` | Vérification Ed25519 et feature gate (pur) ; `native` = store chiffré, RNG, refresh HTTP | ed25519-dalek, sha2, serde… |
| **`immersion-core`** | Toute la logique métier (stockage via `StorageBackend`, HTTP via `HttpClient`, horloge via `Clock`) | platform, addon-protocol, licensing, serde, regex, sha2, flate2, encoding_rs — **ni rusqlite, ni reqwest, ni tauri, ni tokio, ni walkdir** |
| **`immersion-commands`** | **La couche de commandes** : `App::invoke(command, json) -> json` (routage, sérialisation, erreurs, garde 1 Mio), partagée par le desktop et le web. `LicenseStorage` (jeton de licence) | core, platform, addon-protocol, licensing — **aucune dépendance à Tauri, rusqlite, reqwest, tokio** |
| `immersion-native` | `boot`/`AppState` (= `App` + dossier de données), store de licence chiffré (fichier), parcours de dossiers, conversion d'un dictionnaire SQLite hérité | commands, core, platform(native), licensing(native), walkdir, rand, rusqlite |
| `app-tauri` | Une commande générique `invoke` qui **délègue** à `immersion-commands`, plus les commandes qui exigent une boîte de dialogue, le système de fichiers ou le moteur local (`library_choose_folder`, `dictionary_import`, `update_*`, `play_torrent`, `stop_torrent`) ; `TauriEventSink` | commands, native, platform(native), immersion-torrent |
| `immersion-torrent` | Moteur local de lecture des sources `infoHash` (desktop seulement) : session `librqbit` + serveur HTTP de boucle locale | librqbit, axum, tokio |
| **`immersion-web`** | **Liaisons wasm-bindgen** : `init_core(config)`, `invoke(command, json)` + exports de diagnostic. Aucune UI. Vide hors `wasm32` | commands, core, platform(wasm) |

### Les traits (`immersion-platform`) et leurs implémentations
| Trait | Opérations | Native | Web (`wasm`, **écrite et testée**) |
|---|---|---|---|
| `StorageBackend` (async) | **documents JSON par collection** : `get`, `put`, `put_many` (atomique), `delete`, `delete_prefix`, `list(collection, préfixe)` (ordonné par clé), `next_id` ; réglages = collection `settings` | `NativeStorageBackend` : une table SQLite `kv(collection, key, value)` | `WasmStorageBackend` : en mémoire + **adaptateur JS** `{load, save}` par collection (OPFS dans `web/storage-opfs.js`) |
| `HttpClient` (async) | `get`, `post` + `HttpOptions` (timeout, en-têtes, taille max) | `ReqwestHttp` | `WasmHttpClient` : `globalThis.fetch` + `AbortController` ; erreurs `Timeout` / `Network` (CORS) / `TooLarge` |
| `Clock` | `now_unix`, `now_millis` (monotone), `sleep` | `SystemClock`, `OffsetClock` (démarre à une date donnée) | `WasmClock` : `Date.now()`, `performance.now()`, `setTimeout` |
| `EventSink` (sync) | `emit(event, payload)` | `TauriEventSink` (dans `app-tauri`) | `WasmEventSink` : callback JS `(nom, json)` |

Détails : traits `#[async_trait]` objets-sûrs (`Arc<dyn …>`), `?Send` sur wasm32 (`SendSync` s'adapte). `rusqlite` n'est importé que dans `immersion-platform/src/native.rs`
(et dans `immersion-native` pour convertir un dictionnaire SQLite hérité), `reqwest` idem ; `core` n'a plus de `std::fs`/`std::net`/`std::thread`. Ce qui reste natif **par nature** : ouvrir les fichiers de base,
le store de licence chiffré, le parcours de dossiers, la génération d'aléa (l'hôte fournit `fresh_install_id`).

### Décision T7 : `StorageBackend` en documents clé/valeur (option B) — **décidée et réalisée**
* **Choix : option B** (key-value/document), pas SQLite-wasm sur OPFS. Raisons : (1) aucune dépendance C à compiler pour wasm32 (SQLite-wasm exige une toolchain C et un pont OPFS synchrone/Worker) ;
  (2) le refactor est mécanique et **les tests existants garantissent la non-régression** (ils ont été réutilisés tels quels : mêmes API de services, mêmes assertions) ; (3) tout fonctionne identiquement en Node et dans le navigateur.
* **Interface** (pas de `query(filter)` générique) : `list(collection, préfixe)` + clés composées `{profil:012}:{id}` ; les agrégations (totaux, objectifs, séries) se font en Rust sur la liste préfixée. Conséquence : une requête qui n'est pas un préfixe de clé coûte une lecture de la collection ; acceptable aux volumes visés (profil, flashcards, stats journalières) ; à revoir si une collection dépasse ~10⁵ documents.
* **Dictionnaire** : un document par terme (meilleure entrée pré-calculée à l'installation : commun d'abord, puis forme primaire) ⇒ une recherche = un `get`. 219 330 entrées ≈ 600 000 termes.
* **Migration** : les bases SQL des itérations précédentes ne sont **pas** migrées (aucune version publiée). Un dictionnaire SQLite utilisateur (ancien format) est converti à l'import.
* **Limite assumée** : l'adaptateur web écrit **la collection entière** à chaque modification (JSON) : correct pour les petites collections, **lourd pour `dict_terms` et `dict_entries`** (plusieurs dizaines de Mo de JSON chacune). Écriture incrémentale (un fichier par clé, ou IndexedDB) = travail de l'itération 7.

### Garde-fou CI
`scripts/check_wasm_purity.sh` (job `check-wasm`, et test `ca3_ca12_…` dans `immersion-native/tests/platform.rs`) échoue si `core` dépend,
**directement ou transitivement**, de `rusqlite`, `reqwest`, `tauri`, `tokio`, `mio`, `hyper`, `walkdir`, si ses sources utilisent `std::fs`/`std::net`/`std::thread`/`std::time::Instant`/`SystemTime`,
ou si `cargo check -p immersion-core --target wasm32-unknown-unknown` casse. Test de fumée : `cargo build -p immersion-core --target wasm32-unknown-unknown --release`
produit `target/wasm32-unknown-unknown/release/immersion_core.wasm` (vide de bindings : 315 octets, aucun export).
Compromis assumé : la feature `native` de `core` n'existe plus que comme marqueur vide (le contrat « `cargo check` passe avec et sans » est tenu) ; le paquet s'appelle
`immersion-core` (`core` est un nom réservé de Rust). Le moteur SQL reste du **SQLite** (requêtes `INSERT … ON CONFLICT`, `sqlite_master`) : le backend web devra offrir un SQLite (wasm) ; ce n'est pas un stockage clé/valeur.

## Limites par plateforme
| Plateforme | Limite | Statut |
|---|---|---|
| **Linux (WebKitGTK 2.52.6)** | `preservesPitch = false` avec `playbackRate ≠ 1` posés avant `play()` ⇒ **aucun son** ; posés après le début de la lecture ⇒ la hauteur ne change pas (440 Hz mesuré). Constaté à l'identique avec `<audio>` et `<video>` nus (page vide, sans notre code) et avec Vorbis, MP3, Opus, AAC (`scripts/audio_pp_probe.py`, `docs/audio/probe.json`). **Ce n'est pas un bug de l'application** : limite de la plateforme, assumée. L'application n'utilise que `preservesPitch = true` ; ne pas proposer « changer la hauteur » sous Linux. Note visible dans l'écran Soutenir. | confirmé |
| Linux | Lecteur de la webview : codecs selon GStreamer (HEVC/AV1 non garantis), ASS en texte seulement — **libmpv les contourne** | confirmé / connu |
| **Windows (WebView2)** | `preservesPitch = false`, codecs HEVC/AV1, polices japonaises, `asset://` : **non vérifiés** | ⚠ jamais testé |
| **macOS (WKWebView)** | idem ; DMG construit mais jamais lancé ; pas de WebDriver pour WKWebView (pas d'E2E possible avec tauri-driver) | ⚠ jamais testé |
| Toutes | Pas de pitch-shift sans préservation sur WebKitGTK ; ASS stylé/karaoké non rendu ; une seule piste audio sélectionnable | connu |

## Cible web (itération 6)
*Conception uniquement — aucun code web n'est écrit dans cette itération.*

**Compilation (réalisée en itération 6).** `immersion-web` (liaisons) + `immersion-commands` + `immersion-core` en `wasm32-unknown-unknown` via `wasm-pack build crates/web --target web` ; `wasm-bindgen` expose `init_core(config)` et `invoke(command, json)` (JSON dans/hors). Taille mesurée : voir `docs/web-limitations.md`.
Prérequis de dépôt : `rustup target add wasm32-unknown-unknown` (`docs/dev-setup.md`).

**Transport unifié (réalisé côté Rust ; l'UI web reste à faire).** Une seule fonction `invoke(cmd, args)` côté frontend (`frontend/api.js`, qui accepte aussi `globalThis.immersionInvoke` pour le web) : en desktop elle appelle `window.__TAURI__.core.invoke` (IPC Tauri, inchangé), en web elle appelle le
module WASM (`invoke(command, json)` de `immersion-web`). Les commandes retournent déjà du JSON ≤ 1 Mio (garde `ipc_guard` dans la couche de commandes) : le contrat est identique.
La composition des commandes est désormais dans `immersion-commands` (sans Tauri) : `app-tauri` n'expose plus qu'un `invoke` générique qui y délègue.

**Implémentations WASM (écrites et testées en itération 6)** : `WasmStorageBackend` (mémoire + adaptateur JS ; OPFS dans le navigateur), `WasmHttpClient` (`fetch`), `WasmEventSink` (callback JS),
`WasmClock` (`Date.now()` / `setTimeout`). Le client d'addons et l'agrégation passent par `HttpClient` + `Clock` (aucune dépendance tokio/reqwest). Tests : `scripts/wasm-smoke-test.mjs` (Node.js) et
`scripts/wasm-browser-test.mjs` (Chromium headless : OPFS, rechargement de page, CORS). **Limites des tests** : un Chromium headless, pas Firefox/Safari ; l'adaptateur OPFS a été exercé dans Chromium uniquement.

**Limitations connues du web.**
* **Pas de bibliothèque locale** (pas de parcours de dossiers ni d'`asset://`) ; éventuellement File System Access API, Chromium seulement.
* **Codecs** : ceux du navigateur (H.264/AAC partout, VP9/Opus/WebM, HEVC/AV1 variables)  ; la version web n'a pas de libmpv (lecteur mpv : application de bureau seulement).
* **Sous-titres ASS** dégradés : conversion en VTT (perte des styles/karaoké) ou `libass-wasm` (poids, complexité).
* **CORS** : un addon doit répondre avec `Access-Control-Allow-Origin` (le SDK le fait ; un addon tiers non). Pas de proxy fourni par le projet (C5) : un addon sans CORS ne fonctionnera pas en web.
* Mixed content : une page HTTPS ne peut pas appeler un addon `http://` (hors `localhost`).
* Pas de mises à jour via le plugin updater (le navigateur se met à jour par déploiement).
* Stockage : quota/éviction du navigateur (demander `navigator.storage.persist()` ; export de sauvegarde gratuit toujours disponible, C3).

**Licence en WASM.** Ed25519 (vérification `ed25519-dalek`) et le feature gate sont **déjà portables** (`licensing` sans `native`). Seul le **stockage du jeton** change : le store chiffré
sur fichier (`LicenseStore`, natif) est remplacé par un `LicenseStorage` à écrire, au-dessus de `StorageBackend` (IndexedDB/OPFS), avec une clé dérivée de l'identifiant d'installation
(non secrète : même modèle de menace que le natif). La clé publique est injectée au build comme en natif. Le niveau de confiance est identique (vérification hors-ligne côté client).

## Limite connue de la plateforme Linux : `preservesPitch = false`
Investigation (T11, `scripts/audio_pp_probe.py`, `docs/audio/probe.json`) : avec `preservesPitch = false` et `playbackRate ≠ 1` **posés avant `play()`**,
WebKitGTK n'émet **aucun son** ; posés **après** le début de la lecture, la hauteur ne change pas (440 Hz mesuré). Constaté **à l'identique** avec
`<audio>` et `<video>` nus (page vide, sans notre code), avec Vorbis, MP3, Opus et AAC. **Ce n'est donc pas un bug de notre code** : c'est un comportement
de WebKitGTK 2.52.6. Conséquence : « changer la hauteur » ne doit pas être proposé sous Linux avec ce moteur ; l'application n'utilise que `preservesPitch = true`.
WebView2 / WKWebView peuvent se comporter différemment : **à vérifier** (Windows : `docs/smoke-windows/README.md`).

## Dettes techniques connues
Chaque dette a un TODO bloquant (condition à remplir avant l'étape indiquée).

| Dette | TODO bloquant |
|---|---|
| **Jeton de sync en clair** dans la base locale (`settings.sync_token`) | **À chiffrer avant tout backend réel** (chiffrement comme le store de licence, ou trousseau de l'OS). **Bloque l'itération 4 si le sync est activé.** |
| **Export APKG non implémenté** (CSV et JSON seulement) | Format natif Anki reporté. Le CSV est fonctionnel mais perd les médias (audio du mot, capture de la scène). **À implémenter avant commercialisation.** |
| **Test audio humain** | Le test d'écoute (voix naturelle à 0.75×/0.5×) n'est pas automatisable. La **mesure objective de hauteur** tourne en conteneur (`scripts/run_audio_pitch_linux.sh`) ; l'**écoute humaine reste à faire** sur une machine avec haut-parleurs : procédure et état dans `docs/audio-pitch-test.md`. **À faire avant toute distribution publique.** |
| **Windows** | Smoke test **partiel** déclaré par le propriétaire (installation, démarrage, lecture, addon : OK ; licences, dictionnaire installé, désinstallation : non testés). Procédure et état dans `docs/smoke-windows/README.md`. **TODO bloquant : exécuter le parcours sur Windows avant toute distribution Windows ; intégrer en CI via tauri-driver + msedgedriver (job `windows-build` manuel dans `immersion-e2e.yml`, à fiabiliser).** |
| **macOS** | Jamais construit ni testé. **Bloque toute distribution macOS** (signature + notarisation requises, voir `docs/release.md`). |
| **Analyse grammaticale approximative** | Segmentation par dictionnaire + règles, pas un analyseur morphologique (vibrato/lindera non embarqué : taille et licence du modèle à décider). **À remplacer avant de la présenter comme « analyse morphologique ».** |
| **Dictionnaire : asset construit et vérifié, publication à déclencher** | Asset réel (JMdict 3.6.2, 219 330 entrées, 9,4 Mo gzip) construit et installé/testé sur données réelles, mais la release `dictionary` n'est **pas publiée** (création de release impossible depuis la session) : lancer le workflow `immersion-dictionary.yml`. **Le dépôt est privé : ses assets ne sont pas téléchargeables par les utilisateurs** — rendre le dépôt public ou héberger ailleurs avant la release. D'ici là le bouton « Télécharger » affiche un message clair (jamais d'erreur 404 brute). |
| **Cycle d'auto-update jamais exécuté de bout en bout** | Plugin et signature configurés ; le cycle N → N+1 sur une vraie release n'a pas été joué. Voir `docs/release.md`. **Bloque la première release publique.** |
| **Clé de signature de mise à jour de développement** | La clé publique de `tauri.conf.json` correspond à une clé de dev. **À régénérer (clé de production, privée hors dépôt) avant la première release**, sinon les mises à jour d'une version publiée seraient signables par quiconque détient la clé de dev. |
| **Persistance web : collection entière réécrite à chaque modification** | `dict_terms` ≈ 80 Mo de JSON réécrits à l'installation ; adaptateur OPFS à rendre incrémental (itération 7). |
| **Pas encore d'UI web** | Seules la couche de commandes, les liaisons WASM et une page de vérification existent (itération 7). |
| **Shadowing (T10)** | Reporté à l'itération 4. |

## Licence
Token `IMS1.<payload>.<sig>` signed Ed25519 **offline**; the app embeds only the public key
(`IMMERSION_LICENSE_PUBLIC_KEY` at build time, zero key otherwise). Stored encrypted
(ChaCha20-Poly1305) in the data directory. Monthly licences keep a 3-day grace period.
`licensectl keygen|issue|verify|machine` is the issuing tool; keep the secret key off the repo.

## Building
```bash
cargo test --workspace --features app-tauri/dev-keys && cargo clippy --workspace --all-targets --features app-tauri/dev-keys -- -D warnings
cargo build -p app-tauri --features custom-protocol,dev-keys   # dev only; release builds inject the keys (docs/release.md)
node --test frontend/tests/sources.test.mjs frontend/tests/langs.test.mjs frontend/tests/translation.test.mjs frontend/tests/mpv.test.mjs frontend/tests/subtitles-online.test.mjs   # UI rendering tests (sources, dictionary languages)
scripts/run_e2e_ci.sh                            # runtime E2E scenario (see docs/runtime-smoke-test.md)
```
A binary built without `--features custom-protocol` does not embed the frontend (blank window).
Linux needs the Tauri system libraries (`webkit2gtk-4.1`, `libgtk-3-dev`, …).
