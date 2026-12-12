# Addon « Nyaa » — des sources pour l'immersion, version brute d'abord

Programme **séparé** de l'application : l'application ne l'embarque pas, ne le connaît pas et ne l'indique nulle part. Tu le lances toi-même,
puis tu colles son adresse dans **Addons → Ajouter par adresse**.

```text
cargo run --release -p nyaa-addon          # écoute sur http://127.0.0.1:7010
# puis dans l'application : Addons → http://127.0.0.1:7010/manifest.json
```

(Sans Rust : l'exécutable `nyaa-addon` est produit par le workflow « Immersion — release installers » (job `addon-nyaa`, artefact `nyaa-addon-…`) ; lance-le tel quel.)

## Ce qu'il fait
Pour un épisode demandé par l'application (`anilist:<id>:<épisode>`) :
1. il demande les titres à AniList (romaji, anglais, natif, synonymes latins) ;
2. il cherche dans le flux RSS de nyaa.si, d'abord la catégorie **« Anime - Raw »**, puis toutes les catégories d'anime ;
3. il ne garde que les publications de **cet épisode** (ni lots, ni coffrets, ni plages `01-12`, ni autre saison) qui ont au moins un seeder ;
4. il répond avec des sources `infoHash` (+ trackers publics), **raws d'abord**, puis par nombre de seeders.

Les noms affichés disent ce que c'est : `Nyaa · RAW`, `Nyaa · MultiSub` (sous-titres intégrés en plusieurs langues, pas incrustés), `Nyaa · sub`.
Une version « RAW » n'a pas de sous-titres dessinés dans l'image : les sous-titres japonais viennent alors du bouton
**« Sous-titres en ligne… »** du lecteur (Jimaku, miroir ajatt) ou de la piste intégrée si le fichier en a une.

## Limites
* Aucun lot : on ne sait pas, d'ici, lequel de ses fichiers est l'épisode. Si seul un lot existe, l'épisode n'est pas listé.
* Une suite dont le titre AniList n'a pas de « 2nd Season » dans son nom peut ne rien trouver (les publications disent `S2`).
* Cache de 10 minutes par épisode (pour ne pas solliciter nyaa.si à chaque clic) ; délai de 6 s par requête.
* Les adresses de nyaa.si et d'AniList sont modifiables : `NYAA_ENDPOINT`, `ANILIST_ENDPOINT`, `NYAA_ADDON_ADDR`.
* Tu es responsable de ce que tu regardes : respecte le droit d'auteur de ton pays.

## Tests
`cargo test -p nyaa-addon` (services simulés, sans réseau) ; contrôle réel : `cargo test -p nyaa-addon --test http -- --ignored --nocapture`.
