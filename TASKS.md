# TASKS — lecteur, sous-titres, recherche et resynchronisation

État au 2026-12-11. Les cases cochées sont faites **et** vérifiées par un test ou un parcours automatisé ; ce qui n'est vérifié qu'en CI ou pas du tout est dit.

## Direction actuelle (2026-12-12) — Mirukana privé, `desktop/`

Mirukana devient une application **privée, pour un seul utilisateur** : plus d'add-ons, de financement, de licence ni de distribution. Tout ce qui suit (l'application Tauri « Immersion » décrite plus bas) est **remplacé** par `desktop/` : egui + libmpv en OpenGL (code de la 4.2.1 + moteur torrent), Windows x64 et macOS Intel x86_64. L'ancien espace de travail reste dans le dépôt en attendant une décision de suppression.

Fait et vérifié (Linux, vrai libmpv, test graphique sans écran) :
- [x] Sous-titres **officiels** : mpv dessine l'ASS tel qu'écrit ; une sonde libmpv cachée (`crates/sub-probe`) mesure où le texte tombe (comparée à un vrai rendu : `tests/ground_truth.rs`) et l'application pose dessus des boîtes cliquables invisibles. Repli : pistes intégrées non mesurables → ligne « Propre » dessinée par l'application.
- [x] Aucun recalage automatique : l'offset se règle à la main (−0,2 s / +0,2 s) ; l'alignement par l'audio ne part que sur demande (menu « Sous-titres ▸ Avancé »). Plus de pré-chargement qui bloque le démarrage.
- [x] Titres du catalogue : français (synonyme AniList clairement français) → anglais → romaji ; jamais le japonais s'il existe un titre latin.
- [x] Sources : liste complète, « ★ Meilleur choix », **aucun lancement automatique** (case « Toujours lancer la meilleure » décochée par défaut) ; les autres épisodes de la série sont rejetés au classement.
- [x] Sous-titres japonais automatiques : piste intégrée → fichier du torrent → Jimaku (clé de l'utilisateur) → miroir AJATT → Kitsunekko ; essayé en réel sans clé : trouvé via AJATT.
- [x] Ligne de traduction sous le japonais, activable : piste de la release dans la langue choisie (français par défaut) sinon traduction automatique.
- [x] Style des sous-titres **naturel** par défaut (police régulière, taille modérée, contour fin, taille réglable) appliqué à l'identique par mpv et par la sonde ; option « Style d'origine du fichier » pour garder le style ASS. Vérifié : texte dans l'image, surlignage au survol aligné.
- [x] Fichiers bilingues japonais/chinois : les lignes sans kana sont retirées avant l'analyse, la transcription, la copie donnée à mpv et la sonde (3 tests). Ligne que la sonde ne peut pas mesurer : dessinée par l'application (cliquable), copie de mpv masquée.
- [x] Interface **en français** (barres, menus, fenêtres, catalogue, sources, notifications) avec bulles d'aide ; menus réduits à « Sous-titres » (langue JP/FR/EN, recherche, pistes, « Avancé » : Whisper, alignement, synchro profonde) et « Réglages » (lecture, sous-titres, traduction, transcription, Anki).
- [x] Catalogue : 20 catégories en plus des 4 lignes de base (Shōnen, Isekai, Seinen, Shōjo, Josei, Action, Aventure, Comédie, Romance, Fantasy, SF, Tranche de vie, Sport, Mecha, Surnaturel, Mystère, Psychologique, Horreur, Drame, Musique) ; bouton « Voir tout › » par ligne → grille de la catégorie, 30 titres de plus par « Charger plus ».

Non vérifié : exécution sous Windows et macOS Intel (seuls les tests de CI sur ces systèmes), carte graphique réelle, vidéo HEVC 10 bits dans le chemin OpenGL (noire sous llvmpipe), vrais torrents, précision de la sonde avec les polices de l'utilisateur, pistes intégrées sans fichier de sous-titres externe (non mesurables), zoom/panscan.

## Décisions (3 approches chacune, la plus simple retenue)

### 0. Image des vidéos que la WebView ne décode pas (HEVC, 10 bits) *dans la fenêtre*
| Approche | Pour | Contre |
|---|---|---|
| (a) libmpv rend en OpenGL dans une texture partagée avec la fenêtre (comme l'ancienne version egui) | fluide, GPU | impossible dans une WebView (pas de surface GL partagée) ; il faudrait une fenêtre fille native par plateforme |
| (b) transcodage ffmpeg à la volée vers un format que la WebView lit | un seul lecteur | ffmpeg obligatoire, latence, CPU, licence |
| (c) libmpv en rendu logiciel → JPEG sur `127.0.0.1` → `<img>` | portable, tout reste dans la fenêtre, sous-titres HTML cliquables, libmpv déjà embarqué | CPU, pas d'ASS stylé ; fluidité à mesurer sur Windows |

**Retenu : (c)** — la fenêtre séparée mpv (sans sous-titres cliquables) a été rejetée à l'essai. Voir `docs/architecture.md` § « Lecteur libmpv intégré ».

### 1. Moteur de lecture
| Approche | Pour | Contre |
|---|---|---|
| (a) `<video>` de la WebView seul | zéro dépendance, clic sur les sous-titres natif | H.264/AAC et VP9/Opus seulement ; MKV/HEVC/AVI/DTS souvent illisibles |
| (b) libmpv seul (comme l'ancienne version egui) | tous codecs, ASS complet, toutes pistes | fenêtre native séparée, plus lourd à embarquer |
| (c) `<video>` + remux/transcodage ffmpeg à la volée | un seul lecteur | ffmpeg obligatoire, latence, CPU, licence à embarquer |

**Retenu : (a) par défaut, (b) en secours** — déjà en place (`crates/immersion-mpv`, libmpv chargé à l'exécution, embarqué LGPL sur Windows). La page propose mpv dès que la WebView ne sait pas lire le fichier. (c) écartée : plus complexe que (b) pour un résultat inférieur.

### 2. Sous-titres
| Approche | Pour | Contre |
|---|---|---|
| (a) `<track>` WebVTT natif | rendu natif | pas de mots cliquables |
| (b) cues analysées par `immersion_core::study`, rendues en HTML par la page | mots cliquables, bilingue, dictionnaire | ASS réduit à texte + temps |
| (c) tout dans mpv (`sub-text`) | ASS complet | page séparée de l'image |

**Retenu : (b)** pour la lecture dans la fenêtre, (c) quand mpv lit. Les fichiers voisins sont listés par `immersion-native::subtitles_local` (sans réseau).

### 3. Recherche de sous-titres japonais
| Approche | Pour | Contre |
|---|---|---|
| (a) Kitsunekko (comme `online.rs` de l'ancienne version) | source connue | index HTML fragile, le site change |
| (b) Jimaku (API, clé de l'utilisateur) + miroir `subtitles.ajatt.top` | API documentée, cache | clé personnelle requise pour Jimaku |
| (c) sous-titres embarqués seulement | aucun réseau | rien pour les vidéos sans piste japonaise |

**Retenu : (b)**, une requête uniquement sur clic (test `commands.rs` sur serveur factice ; parcours navigateur `player-local.mjs`).

### 4. Resynchronisation
| Approche | Pour | Contre |
|---|---|---|
| (a) `alass-core` | alignement avec coupures | **licence GPL-3.0, incompatible avec le MIT du projet** (l'application embarque déjà une libmpv choisie LGPL pour cette raison) |
| (b) corrélation croisée maison : activité de parole (énergie) contre cues, décalage + dérive linéaire | MIT, ~300 lignes, testable | pas de détection de coupures au milieu du film |
| (c) décalage manuel seul | trivial | fastidieux |

**Retenu : (b) + (c)**. alass n'est pas intégré ; s'il devient nécessaire il devra vivre dans un programme séparé (comme l'addon Nyaa), jamais lié à l'application.

## Fait

- [x] Lecture locale dans la fenêtre : image, son, seek, vitesse, boucle A-B, plein écran ; secours mpv (tests `player-page.mjs`, `player-mpv.mjs`).
- [x] Sous-titres cliquables + dictionnaire v2 (carte, accents, désinflexion).
- [x] Double sous-titre (japonais + 2ᵉ langue) ; traduction en surimpression.
- [x] **Chargement automatique des sous-titres voisins** (`.srt/.ass/.ssa/.vtt` du dossier de la vidéo, japonais d'abord, Shift-JIS/UTF-16 lus) — `subtitles_local` (6 tests) + `player-local.mjs`.
- [x] **Décalage manuel** ±0,1 s (boutons, touches Z/X ; `sub-delay` côté mpv) — `subsync.test.mjs`, `player-local.mjs`.
- [x] **Resynchronisation depuis l'audio** (`resync.rs`, ffmpeg) — constante, avec dérive, refus sur sous-titres sans rapport, silence ; test avec un vrai fichier MKV/Opus encodé par ffmpeg (12 tests natifs).
- [x] Recherche en ligne : Jimaku + ajatt, un clic, y compris depuis un fichier de la bibliothèque associé à AniList (`catalog_media`).
- [x] Aucune requête réseau avant un clic (vérifié dans `player-local.mjs` : lire un fichier local n'appelle ni recherche, ni téléchargement, ni catalogue).

## Limites connues

- La resynchronisation ne corrige **pas** une coupure au milieu du film (publicité retirée) : un décalage + une dérive seulement. Elle refuse d'appliquer quand la correspondance n'est pas nette.
- Elle exige `ffmpeg` dans le `PATH` (non embarqué) ; sans lui le message dit quoi faire et le décalage manuel reste disponible.
- La détection de parole est une simple énergie dans la bande voix : fiable sur les dialogues, moins avec beaucoup de musique. **Testée sur signaux synthétiques et sur un conteneur encodé par ffmpeg, pas sur de l'audio d'anime réel.**
- Resynchronisation disponible dans le lecteur de la fenêtre et dans le lecteur libmpv intégré (cues de la page) ; avec la fenêtre mpv séparée : décalage manuel seulement.
- Les pistes de sous-titres incrustées dans un MKV ne sont visibles que sous libmpv (intégré : réplique en cours seulement, pas de transcript).
- Lecteur libmpv intégré : styles ASS non rendus (la page dessine le texte) ; fluidité d'un 1080p HEVC 10 bits en rendu logiciel + JPEG **non mesurée** ; non testé sous Windows/macOS/WebView2.

## Bloqué (actions humaines)

- [ ] **Smoke test Windows** (`docs/smoke-windows/README.md`, lignes 3c–3e) : lecture, fichiers voisins, décalage, resynchronisation avec ffmpeg installé. La release publique reste bloquée par lui.
- [ ] Essayer la resynchronisation sur de vrais épisodes (avec musique) et signaler les faux positifs.
- [ ] Décider si `ffmpeg` doit être embarqué (licence : build LGPL uniquement) ou documenté comme prérequis.
