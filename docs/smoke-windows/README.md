# Smoke test Windows — **PARTIELLEMENT EXÉCUTÉ** (voir `results.md`)

> Un premier passage partiel a été déclaré par le propriétaire (installation, démarrage, lecture, addon) ; détail et étapes restantes dans `results.md`. Le texte ci-dessous est l'état initial.

**Statut : aucun résultat.** Aucune machine Windows (ni VM) n'était accessible depuis la session de développement
(`list_computer_folders` ne retourne aucun ordinateur ; l'environnement est un conteneur Linux). Ce dossier ne contient
donc **ni logs ni captures Windows** : il en contiendra quand le parcours aura été joué sur une vraie machine.
Rien ici ne doit être lu comme « testé sur Windows ». Dette technique bloquante : voir `docs/architecture.md`.

## Ce qu'il faut faire (≈ 45 min)
Prérequis : Windows 10/11 avec WebView2 (inclus dans Windows 11), un PC *propre* si possible.

1. **Obtenir l'installateur packagé** (pas le code source) : lancer le workflow *Immersion — release installers*
   (`workflow_dispatch`, ou un tag `immersion-v…`) et télécharger le `.msi` (ou `-setup.exe`) de la release brouillon.
   Noter son SHA-256 (`Get-FileHash`) et le comparer à `SHA256SUMS.txt`. Noter l'avertissement SmartScreen (installateur non signé).
2. Installer le `.msi`, lancer « Immersion » depuis le menu Démarrer.
3. Pour les licences de test : sur une machine de dev, `licensectl issue <secret.key> lifetime`,
   `… monthly -2` (dans la grâce) et `… monthly -4` (expirée) avec **la clé dont la publique est dans l'installateur**.
   (L'installateur de CI utilise `IMMERSION_LICENSE_PUBLIC_KEY` du dépôt ; un build de test local : `set IMMERSION_LICENSE_PUBLIC_KEY=…`.)
4. Rejouer, en notant PASS/FAIL et en capturant l'écran à chaque étape (dossier `docs/smoke-windows/`), le même parcours que
   `docs/runtime-smoke-test.md` :

| # | Étape | À vérifier spécifiquement sur Windows |
|---|---|---|
| 1 | Premier lancement, **réseau coupé** (désactiver la carte réseau) | bibliothèque vide ; aucun addon ; Découvrir n'émet aucune requête ; pas de pare-feu qui s'affiche pour l'app (C1) |
| 2 | Ajouter `hello_world` (`cargo run -p addon-sdk --example hello_world`, dossier `media\test.webm`) via `http://127.0.0.1:7000/manifest.json` | validation du manifeste ; accès loopback autorisé |
| 3 | Lire la vidéo : image, **son**, sous-titres bilingues | **codecs WebView2** : tester WebM VP8/Opus **et** MP4 H.264/AAC ; HEVC/AV1 (selon extensions Windows) |
| 3b | **Polices japonaises** | les sous-titres, le popup dictionnaire, les `<ruby>` (furigana) s'affichent sans « tofu » ; noter la police utilisée |
| 4 | Dictionnaire : Réglages → « Télécharger » (ou importer un fichier), clic sur un mot | popup ; mot sauvegardé ; fonctionne ensuite hors ligne |
| 5 | Ralentissement 0.75×, 0.5× | voir `docs/audio-pitch-test.md` (écoute humaine) |
| 6 | Boucle A-B | répète |
| 7 | Licence `lifetime` | fonctions avancées débloquées |
| 8 | Licence `monthly -2` puis `monthly -4` | grâce puis verrouillage ; base et fonctions gratuites intactes (export CSV/JSON, dictionnaire, lecture) |
| P | **Permissions Tauri v2 / fichiers** | le sélecteur de dossier (Bibliothèque locale) ouvre la boîte Windows ; un dossier choisi est lisible dans `<video>` via `asset://` (étendue dynamique) ; **un dossier non choisi n'est pas lisible** ; `%APPDATA%\app.immersion.player` contient la base |
| U | Désinstallation | l'application disparaît, les données utilisateur restent (ou sont documentées) |

5. Écrire les résultats dans `docs/smoke-windows/results.md` (modèle : `docs/runtime-smoke-test.md`), joindre logs et captures,
   puis remplacer ce statut. Toute défaillance bloquante (crash, perte de données, violation d'invariant) est un bug à corriger.

## Points à surveiller (hypothèses non vérifiées)
* Chemins Windows dans la portée du protocole d'assets (`C:\…` avec `\`) : `allow_directory` + `convertFileSrc` doivent s'accorder.
* `asset://` sur WebView2 s'écrit `http://asset.localhost/…` : la CSP de `tauri.conf.json` l'autorise explicitement.
* WebView2 ne lit pas tous les codecs (HEVC dépend de l'extension Microsoft ; AV1 dépend du matériel/extension).

## Contenu de test réel (addon « Ma bibliothèque »)
Pour jouer le parcours avec **vos propres fichiers japonais** (aucun contenu n'est fourni par le projet) : suivez `docs/addon-local-library.md`. L'addon est un projet séparé, non préinstallé.

| # | Étape | Attendu |
|---|---|---|
| C1 | Lancer `local-library-addon` sur un dossier de test, installer `http://127.0.0.1:7100/manifest.json` dans **Addons** | « installé » ; le pare-feu Windows ne demande rien (boucle locale) |
| C2 | Titre AniList lié au fichier → **Sources** | la source « Bibliothèque locale » est lisible (non grisée) |
| C3 | Lire ; avancer et reculer dans la vidéo | image + son ; le seeking fonctionne (plages `Range`) |
| C4 | Sous-titres `.ja.srt` + `.en.srt` | les deux langues proposées, mode bilingue ; un `.ass` s'affiche (styles perdus) |
| C5 | Cliquer un mot japonais | popup du dictionnaire, mot sauvegardable |
| C6 | Export CSV | fichier produit (gratuit, même sans licence) |
| C7 | Arrêter l'addon pendant la lecture | pas de plantage de l'application |
