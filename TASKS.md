# TASKS — addon « bibliothèque personnelle » (option B)

Choix : **Option B** (bibliothèque personnelle). Raison : la vérification du statut de domaine public de films japonais (option A) exige un accès à Internet Archive et à ses pages de licence, indisponible ici ; et des sous-titres de films réels ne se fabriquent pas sans les voir. L'option B est vérifiable ici (ffmpeg présent, fichiers locaux).

## Fait
- [x] T5 configuration (`config.toml` + variables d'environnement, clés inconnues refusées), scan non récursif par défaut, profondeur configurable
- [x] T6 catalogue : titre nettoyé, année, identifiant stable, poster par `ffmpeg` (optionnel, mis en cache)
- [x] T7 serveur Axum : manifeste, catalogue, meta, stream (`url` locale), subtitles, `/media/{id}` avec `Range` (206/416), accès **par identifiant seulement**, contrôle de `Host`, CORS fermé par défaut
- [x] T8 documentation : `addons/local-library/README.md`, `docs/addon-local-library.md`, avertissement droits d'usage
- [x] T9 tests (13) : scan, titres, manifeste, catalogue ≥ 5, flux + Range (plage, ouverte, suffixe, 416), sous-titres JP/EN/ASS parsables, liens AniList, hôtes/origines refusés, configuration, bout en bout avec le client du protocole, poster (ffmpeg), **grep : addon non câblé dans l'application**
- [x] T10 `docs/smoke-windows/README.md` : section « Contenu de test réel »
- [x] CA1/CA2 : tests et clippy du crate verts (le workspace entier est relancé en CI)

## Non fait (limites assumées)
- [ ] Jellyfin / Plex : non implémentés (options refusées par la configuration)
- [ ] Appariement automatique titre → AniList (demanderait un accès réseau à l'addon) : remplacé par un lien explicite (`anilist-<id>` dans le nom ou table `[anilist]`)
- [ ] Option A (domaine public) : non faite, voir le choix ci-dessus

## Bloqué (actions humaines)
- Test sur Windows de l'addon et de la lecture (section C1–C7 du smoke test) : à faire par le propriétaire, avec ses propres fichiers.
- Rien d'autre.

## Hors périmètre (brief reçu ensuite : « addon Nyaa.si + moteur torrent »)
Refusé : c'est un scraper d'un site de torrents (contenu majoritairement protégé), contraire à la règle C2 en vigueur. Non implémenté.
