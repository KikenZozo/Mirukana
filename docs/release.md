# Publier une version

## ✅ Checklist de déblocage (actions humaines requises avant toute release publique)
Ces actions ne peuvent **pas** être faites depuis la session de développement (pas de tag, pas de release, pas de secrets Actions,
pas de machine Windows/macOS). Ces actions sont faites par le propriétaire ; l'assistant n'a rien publié (ni tag, ni release). **État au 2026-12-10** (colonne « Fait ? », déclaré par le propriétaire sauf mention) :

| # | Action | Temps | Comment / doc | Fait ? |
|---|---|---|---|---|
| 1 | **Merger #13, puis changer la base de #14 sur `main`** (puis rebaser si besoin) | 10 min | Revue des PR sur GitHub ; la #14 est empilée sur la branche de la #13 (§ Séquence des PR ci-dessous) | ✅ moot : le dépôt a été recréé avec un **historique neuf** (ancien dépôt gardé en archive privée) ; plus de PR empilées |
| 2 | **Rendre le dépôt public** (ou héberger ailleurs le dictionnaire et le feed de mise à jour) | 5 min + décision | Sans cela, les assets de release ne sont **pas téléchargeables** par les utilisateurs (dictionnaire, installateurs, `latest.json`). Settings → General → Danger Zone → *Change visibility*. Vérifier avant : licences des dépendances, aucun secret dans l'historique | ✅ le nouveau dépôt est **public** |
| 3 | **Ajouter les secrets de signature** dans GitHub (Settings → Secrets and variables → Actions) | 30 min | `IMMERSION_LICENSE_PUBLIC_KEY`, `IMMERSION_UPDATER_PUBLIC_KEY`, `TAURI_SIGNING_PRIVATE_KEY` (+ `_PASSWORD`) ; macOS : `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` ; Windows : certificat de signature de code (`bundle.windows.certificateThumbprint` — le workflow ne le gère pas encore, voir § Signature de code). Génération des clés : § Clés. **Jamais** les clés `DEV_*` | ✅ les 4 secrets de signature sont ajoutés (non vérifiables par l'assistant ; le dry-run de release les a pris en compte : « Using the repository secrets ») |
| 4 | **Lancer le workflow `immersion-dictionary.yml`** (Actions → *Immersion — publish the dictionary asset* → Run workflow) | 10 min | § Release du dictionnaire. À faire **après** l'action 2 pour que le bouton « Télécharger » fonctionne chez les utilisateurs | ☐ **pas fait** (le workflow publie une release publique : à lancer par le propriétaire) |
| 5 | **Allumer le runner Windows self-hosted et lancer le job manuel `windows-build`**, puis exécuter le smoke test sur le **binaire installé** | 1 h 30 | Actions → *Immersion — tests & E2E* → Run workflow (job `windows-build`) ; procédure : `docs/smoke-windows/README.md` ; résultats à écrire dans `docs/smoke-windows/resultats.md`. **Sans ce test, la release publique reste BLOQUÉE** | 🟡 runner lié au nouveau dépôt ; job `windows-build` **vert** ; smoke test sur binaire installé **partiel** (voir `docs/smoke-windows/results.md`) |
| 6 | **Pousser le tag** `immersion-v0.4.0-rc1` (puis `immersion-v0.4.0`) | 5 min + ≈ 30 min de CI | `git tag immersion-v0.4.0-rc1 && git push origin immersion-v0.4.0-rc1` (préfixe `immersion-` : les tags `v*` déclenchent l'ancien workflow egui). Vérifier ensuite § Vérifier un artefact. Le cycle N→N+1 de l'updater se teste avec rc1 puis rc2 (§ Auto-update) | ☐ **pas fait** |

Bonus (non bloquant) : marquer le check **« Immersion — required »** comme obligatoire sur `main` (`docs/ci.md`, 5 min).

> **Itération 6 ne débloque pas la release ; elle prépare la cible web.** Aucune des six actions ci-dessus n'est avancée par le travail sur WebAssembly.

### Séquence des PR
`main` ← **#13** ← **#14** (cette itération et la précédente). Merger #13 ; changer la base de #14 vers `main` (GitHub le propose
automatiquement quand la base est mergée) ; vérifier que la CI reste verte ; merger #14.


> **Statut honnête :** voir la section « Statut réel » en bas. Le workflow de release et l'auto-update sont configurés ; ce
> qui a été réellement exécuté, et ce qui ne l'a pas été, y est listé sans fard.

## Clés : générées hors dépôt, **injectées au build, sans valeur par défaut**
`crates/app-tauri/build.rs` **fait échouer la compilation** si `IMMERSION_LICENSE_PUBLIC_KEY` ou `IMMERSION_UPDATER_PUBLIC_KEY` est absente
(test : `scripts/test_build_keys.sh`, exécuté en CI). Le fichier `tauri.conf.json` ne contient **aucune** clé d'updater.

| Clé | Génération | Où la mettre |
|---|---|---|
| Licence (Ed25519) | `cargo run -p licensing --bin licensectl -- keygen <dossier>` → `public.key` / `secret.key` | publique : secret/variable `IMMERSION_LICENSE_PUBLIC_KEY` (base64, 32 octets) ; **privée : jamais dans le dépôt**, gardée par vous (elle sert à émettre les licences) |
| Mises à jour (minisign) | `cargo tauri signer generate -w <fichier>` → `<fichier>` (privée) + `<fichier>.pub` | publique : secret `IMMERSION_UPDATER_PUBLIC_KEY` (le **contenu** du `.pub`, tel quel) ; privée : secrets `TAURI_SIGNING_PRIVATE_KEY` + `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` |

Build local de release : `IMMERSION_LICENSE_PUBLIC_KEY=… IMMERSION_UPDATER_PUBLIC_KEY=… cargo tauri build -- --features custom-protocol`
(le workflow injecte en plus la clé d'updater dans `tauri.conf.json` pour la génération des artefacts).

**Clés de développement** : la feature `dev-keys` (jamais en release) utilise `crates/app-tauri/dev-keys/DEV_*` (secrets publics, voir le README du dossier) ;
l'application affiche alors un bandeau rouge « BUILD DE DÉVELOPPEMENT ». Commandes de dev : `cargo test --workspace --features app-tauri/dev-keys`,
`cargo build -p app-tauri --features custom-protocol,dev-keys`. Le workflow de release n'active **jamais** `dev-keys`.

## Publier
1. Mettre à jour `version` dans `crates/app-tauri/tauri.conf.json` et `Cargo.toml` ; commit.
2. `git tag immersion-v0.4.0 && git push origin immersion-v0.4.0` (préfixe `immersion-` : les tags `v*` appartiennent à l'ancienne application egui et
   déclenchent **son** workflow de release).
3. Le workflow construit Linux `.deb` `.rpm` `.AppImage` ; Windows `.msi` + `.exe` (NSIS) ; macOS `.dmg`, crée une release **brouillon** avec `latest.json`
   (feed de mise à jour, signatures incluses) et `SHA256SUMS.txt`.
4. Vérifier les artefacts, puis publier le brouillon (le feed `releases/latest/download/latest.json` ne voit que les releases publiées).
5. Vérifier un artefact : `sha256sum -c SHA256SUMS.txt --ignore-missing` (Linux), `Get-FileHash` (Windows), `shasum -a 256` (macOS).

## libmpv dans les installateurs
* **Windows** : `scripts/fetch_libmpv_windows.ps1` télécharge le build **LGPL** de libmpv (shinchiro/mpv-winbuild-cmake, dernière release), l'empile dans
  `crates/app-tauri/libmpv/` (ignoré par git) ; le workflow l'ajoute aux `bundle.resources` du build (config modifiée à la volée, jamais commitée).
  Le job `windows-build` (runner self-hosted) et le job `build` de la release (dry-run) produisent un installateur avec la DLL et vérifient qu'elle est installée.
  La somme SHA-256 de l'archive téléchargée est écrite dans `LIBMPV-NOTICE.txt` (elle n'est pas épinglée : la dernière release est prise).
* **Linux** : `.deb` dépend de `libmpv2`, `.rpm` de `mpv-libs`. L'AppImage n'embarque rien. **macOS** : non embarqué.
* Licence : libmpv LGPL-2.1+ chargé dynamiquement, remplaçable ; ne jamais publier un build **GPL** de libmpv avec l'application.

## Signature de code des installateurs
* **Windows** : sans certificat de signature de code, le MSI/NSIS s'installe mais **SmartScreen affiche « Windows a protégé votre ordinateur »**
  (éditeur inconnu) jusqu'à ce que la réputation se construise. Certificat (OV/EV) via `bundle.windows.certificateThumbprint`. **Non fait.**
* **macOS** : signature « Developer ID » + notarisation **obligatoires** hors App Store ; secrets `APPLE_*` du workflow. **Non faits** : le DMG n'est pas distribuable.
* **Linux** : pas de signature de paquet ; l'intégrité repose sur `SHA256SUMS.txt` et sur la signature des mises à jour.

## Release de test depuis un déclenchement manuel
Actions → *Immersion — release installers* → *Run workflow* → champ `release_tag` (ex. `immersion-v0.4.0-rc2`) : la CI construit les trois
installateurs, crée le tag sur le commit construit et une release **en brouillon** (préversion pour un tag `-rc`), puis ajoute `SHA256SUMS.txt`.
Le propriétaire la publie à la main depuis la page Releases. Champ vide = essai à blanc (artefacts du run uniquement). Un tag sans `-rc` exige les
secrets de signature.

## Release du dictionnaire
Le dictionnaire (JMdict, CC BY-SA 4.0) est un asset **hébergé par le projet**, téléchargé uniquement sur clic de l'utilisateur.
1. Actions → *Immersion — publish the dictionary asset* → *Run workflow*. Champs : `version` (facultatif), `languages` (`all` par défaut :
   JMdict multilingue), `publish` (**`false` par défaut** = essai à blanc : l'asset est construit, testé sur données réelles et attaché à
   l'exécution, rien n'est publié). Le workflow télécharge `jmdict-simplified` et les accents de hauteur Kanjium (CC BY-SA 4.0), exécute les tests du
   constructeur, `scripts/build_dictionary_release.py` (format 2 : entrées, accents ; échoue si la fusion d'accents est insuffisante), puis les tests
   `dictionary_engine` sur l'asset réel. Avec `publish=true` seulement : création de la release GitHub `dictionary` (`jmdict.json.gz`, `manifest.json`,
   `ATTRIBUTION.txt`) et re-téléchargement pour vérifier le SHA-256 (échoue si le dépôt est privé).
2. L'URL du manifeste est `DEFAULT_MANIFEST_URL` (`core/src/dict_install.rs`) ; variable de dev `IMMERSION_DICT_MANIFEST_URL`.
3. À la main (si besoin) : `python3 scripts/build_dictionary_release.py <jmdict-all.json> <version> <url_de_base> <dossier> [accents.txt]`, puis téléverser les 3 fichiers.
4. L'attribution (« JMdict © EDRDG, CC BY-SA 4.0 ») est affichée dans Réglages → Dictionnaire et dans les CGU ; ne jamais la retirer.
5. Vérifier depuis une installation propre : Réglages → *Télécharger* → installation en quelques secondes, recherche hors-ligne. Si l'asset est absent ou le dépôt privé, l'application affiche un message clair (jamais une erreur 404 brute).

## Auto-update
* Aucune vérification automatique (C1) : Réglages → « Rechercher une mise à jour ». L'application interroge
  `https://github.com/KikenZozo/mirukana/releases/latest/download/latest.json`, vérifie la **signature minisign/Ed25519** du paquet avec la clé publique
  embarquée au build, télécharge, installe, demande le redémarrage. Signature invalide ou téléchargement corrompu → **échec, version installée intacte**.
* **Rollback** : pas de retour arrière automatique après une installation réussie. Procédure : repasser la mauvaise release en brouillon (le feed `latest`
  revient à la précédente publiée) et/ou réinstaller l'installateur précédent ; les données (`app_data_dir`) ne sont pas touchées par les mises à jour.
* ⚠ **Feed d'un dépôt privé** : `releases/latest/download/…` n'est pas lisible sans authentification : l'auto-update ne fonctionne pour les utilisateurs
  que si le dépôt (ou un autre hébergement du feed) est **public**.


## Statut réel (itération 4)

### ⛔ Release publique : **BLOQUÉE**
Raisons, par ordre de gravité :
1. **Windows jamais testé** (CA7). Aucun accès à une machine Windows depuis la session ; le runner self-hosted de l'utilisateur était **éteint** (ses checks restent en file d'attente) et le job `windows-build` ne peut être lancé que manuellement (la session ne peut pas déclencher de workflow). Le build MSI/NSIS réussit-il en CI : voir tableau. Le **smoke test sur le binaire installé n'a pas eu lieu** : `docs/smoke-windows/resultats.md` n'existe donc pas (volontairement : aucun résultat inventé).
2. **macOS** : aucun accès à un Mac → **non supporté officiellement** pour cette release ; le DMG se construit (non signé, non notarisé) à titre expérimental.
3. **Dépôt privé** : les assets d'une release (dictionnaire, installateurs) et le feed d'auto-update ne sont **pas téléchargeables par les utilisateurs** tant que le dépôt n'est pas public (ou le feed hébergé ailleurs).
4. **Secrets de signature absents** (`IMMERSION_LICENSE_PUBLIC_KEY`, `IMMERSION_UPDATER_PUBLIC_KEY`, `TAURI_SIGNING_PRIVATE_KEY`…) : la session n'a pas le droit d'écrire les secrets Actions. Sans eux, un tag de release (non `-rc`) échoue volontairement ; un tag `-rc` utilise des clés jetables (jamais de clés de dev).
5. Asset du dictionnaire non publié (workflow `immersion-dictionary.yml` à lancer par le propriétaire).

### Ce qui a été exécuté
| Étape | Résultat |
|---|---|
| **Tag `immersion-v0.4.0-rc1`** | ❌ **non poussé** : la session ne peut pas pousser de tag (« remote end hung up ») ni en créer via l'API (403). Je n'ai pas contourné ce refus. À faire par le propriétaire : `git tag immersion-v0.4.0-rc1 && git push origin immersion-v0.4.0-rc1`. |
| **Essai à blanc du workflow de release** (déclenché par la PR, sans tag, sans publication) | Linux ✅ **`.deb`, `.rpm`, `.AppImage` + `.sig` + SHA256SUMS construits sur le runner GitHub** (artefact `installers-ubuntu-24.04`, ~137 Mo). Windows ✅ **MSI + NSIS construits** (artefact `installers-windows-latest`) — **construits, jamais installés ni lancés**. macOS ✅ DMG construit (non signé), vu au run précédent ; le run le plus récent était encore en file d'attente à la rédaction. |
| Échecs trouvés par l'essai à blanc, corrigés | (1) macOS : variables `APPLE_*` vides ⇒ tentative de signature ⇒ échec ; (2) Windows : `icons/icon.ico` manquant (et `.icns`) ⇒ jeu d'icônes réel ajouté ; (3) les clés de dev étaient ignorées par `*.key` dans `.gitignore` ⇒ CI rouge, corrigé. |
| `.deb` produit par la CI installé + smoke test Linux | ⚠️ **partiel** : les artefacts ne sont pas téléchargeables depuis la session (redirection vers un stockage bloqué). Remplacé par une étape CI qui **installe le `.deb` construit par la CI et vérifie qu'il démarre** (`xvfb`). Le parcours E2E complet a été rejoué sur un `.deb` construit localement (itération 3), pas sur celui de la CI. |
| SHA-256 publiés | ✅ dans l'artefact de l'essai à blanc (`SHA256SUMS.txt`) ; sur tag : job `checksums` (jamais exécuté). |
| `.rpm` | ✅ construit en CI (dry run) ; non installé/testé. |
| Signature de code Windows / notarisation macOS | ❌ non configurées. |

### Cycle de mise à jour N → N+1 (T10) — **NON TESTÉ**
Il exige deux versions publiées (`rc1`, `rc2`) sur un feed lisible par l'application. Impossible ici pour trois raisons indépendantes : pas de push de tag ; dépôt privé (le feed `releases/latest/download/latest.json` n'est pas lisible sans authentification) ; pas de secrets de signature (les clés jetables des RC changent à chaque exécution, donc une rc2 ne serait **jamais** acceptée par une rc1 : ce serait, au mieux, un test du refus de signature).
Ce qui est prêt : plugin, clé injectée au build, bouton explicite, signatures `.sig` générées en CI. **CA10 est donc « documenté », pas « testé ».** Procédure de test pour le propriétaire (avec ses vraies clés en secrets et un dépôt/feed public) : publier `immersion-v0.4.0-rc1`, l'installer ; publier `…-rc2` ; Réglages → « Rechercher une mise à jour » → détection, téléchargement, vérification de signature, redémarrage sur rc2 ; puis falsifier le `.sig` d'une rc3 et vérifier le refus avec version inchangée.
