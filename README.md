# Mirukana — Immersion

Lecteur d'immersion en japonais : catalogue AniList, addons façon Stremio (protocole ouvert, **aucun addon préinstallé**), bibliothèque locale, dictionnaire au clic, sous-titres bilingues, cartes Anki. Application de bureau (Tauri v2) et version web (WebAssembly).

**Principes** : aucune requête réseau sans action explicite de l'utilisateur, aucune télémétrie, aucun proxy ni backend ; les fonctions de base ne sont jamais payantes (lecture, sous-titres, bibliothèque locale, dictionnaire, export/import de vos données). Les fonctions « Supporter » sont débloquées par une licence vérifiée hors ligne (Ed25519). Vous soutenez l'application et son développement. Vous n'achetez pas de contenu.

## Démarrer
- Développement : `docs/dev-setup.md` (clés de développement : `cargo … --features app-tauri/dev-keys`).
- Version web : `docs/web-getting-started.md`, limites : `docs/web-limitations.md`.
- Protocole d'addons : `docs/addon-protocol.md` · Architecture : `docs/architecture.md` · CI : `docs/ci.md`.
- Publier une version : `docs/release.md` (les clés de production sont injectées au build via des secrets ; il n'y a **aucune clé par défaut**).
- Conditions d'utilisation : `docs/CGU.md`.

Licence : MIT (`LICENSE`).
