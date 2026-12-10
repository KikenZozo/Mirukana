# Smoke test Windows — résultats (partiels, déclarés par le propriétaire)

**Source des résultats** : le propriétaire du dépôt, sur sa machine Windows (runner self-hosted `MSI`), **sans captures ni logs joints**. L'assistant n'a pas accès à cette machine : rien ici n'a été observé directement ; chaque ligne est une déclaration. Les étapes non déclarées sont marquées « non testé ».

## Dépôt
Ce fichier est repris de l'ancien dépôt (archivé). Le parcours manuel a été joué sur l'installateur produit par l'**ancien** dépôt (même code). Sur le **nouveau** dépôt : job `windows-build` (tests + compilation sur le PC du propriétaire) ✅ vert (run 48589944469) ; l'installateur du nouveau dépôt (dry-run) a été **réinstallé** par le propriétaire (2026-12-10) et les licences y ont été essayées.

## Binaire testé
Installateur produit par le workflow *Immersion — release installers* (lancement manuel, run 48437567539, branche de dry-run, clés de production du dépôt, **non signé** : SmartScreen avertit), artefact `installers-windows-latest`. Date : 2026-12-09/10.

## CI sur la machine Windows (vérifié par l'API GitHub)
| Job | Résultat |
|---|---|
| `windows-build` — `cargo test --workspace` | ✅ succès (2 min 9 s) |
| `windows-build` — `cargo build -p app-tauri` | ✅ succès (30 s) |

## Parcours sur le binaire installé
| # | Étape | Résultat déclaré |
|---|---|---|
| — | Installation de l'installateur | ✅ « s'est installé correctement » |
| 1 | Premier lancement (bibliothèque vide, pas d'addon) | ✅ « chaque étape a l'air ok » |
| 2 | Écrans / interface, texte japonais | ✅ idem |
| 3 | Lecture d'une vidéo locale (image, son) | ✅ idem |
| 2′ | Ajout d'un addon (`hello_world`) et lecture de sa source | ✅ « les tests ont marché » |
| 1 | Réseau coupé / aucune alerte pare-feu | non précisé |
| 3 | Codecs : WebM VP8/Opus **et** MP4 H.264/AAC ; HEVC/AV1 | non précisé |
| 3b | Polices japonaises (sous-titres, popup, furigana) | non précisé |
| 4 | Dictionnaire : Réglages → Télécharger (asset publié sur le dépôt public, SHA-256 vérifié par la CI) puis recherche | ✅ « le dictionnaire marche » (déclaré, sans détail : usage hors ligne non précisé) |
| 5–6 | Ralentissement, boucle A-B (écoute humaine) | **non testé** |
| 7–8 | Licences `lifetime`, `monthly -2` (grâce), `monthly -4` (verrouillée) | ✅ « les licences marchent » (déclaré globalement, **sans détail par licence** ni captures) ; émises avec la clé de production du propriétaire, installateur issu du nouveau dépôt (dry-run depuis `main`) |
| P | Permissions fichiers (dossier non choisi non lisible, `%APPDATA%`) | non précisé |
| U | Désinstallation | **non testé** |

## Conclusion
Parcours de base **réussi sur Windows** selon le propriétaire : installation, démarrage, lecture, addon. **La release publique reste bloquée** tant que les lignes « non testé / non précisé » (permissions, désinstallation, codecs, polices, détail des licences) ne sont pas jouées. Le dépôt est public et l'asset du dictionnaire publié. Aucun défaut bloquant n'a été signalé.
