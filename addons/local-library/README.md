# Addon « Ma bibliothèque » (`com.immersion.local`)

Un addon **séparé** de l'application, qui sert les vidéos de **votre propre dossier** à l'application Immersion, sur votre machine, via le protocole d'addons.

> **Avertissement.** Cet addon sert les fichiers de votre bibliothèque personnelle. Il est de votre responsabilité de vous assurer que vous avez le droit de visionner ces fichiers. Il ne télécharge, n'indexe et ne proxifie rien : il lit un dossier local et sert ces fichiers en HTTP à cette machine.

* **Non préinstallé** : l'application ne le contient pas, ne l'embarque pas, ne le mentionne pas et ne connaît aucune de ses adresses (test automatique `the_addon_is_not_wired_into_the_application`). Vous l'installez vous-même par son URL, dans l'écran « Addons ».
* **Aucun contenu fourni** : il ne contient aucune vidéo, aucun catalogue de tiers, aucun sous-titre. Il lit ce que vous mettez dans votre dossier.
* **Local seulement** : il écoute sur `127.0.0.1` ; il refuse les requêtes dont l'en-tête `Host` n'est pas le sien (anti « DNS rebinding ») et n'autorise aucune origine web par défaut (CORS fermé), pour qu'une page web ne puisse pas lire votre bibliothèque.

## Lancer
```bash
cp addons/local-library/config.example.toml config.toml   # puis éditez library_path
cargo run -p addon-local-library --bin local-library-addon -- config.toml
# ou, sans fichier :  IMMERSION_LOCAL_LIBRARY_PATH="C:\Videos" cargo run -p addon-local-library --bin local-library-addon
```
Affiche `N video file(s) found` puis l'adresse du manifeste : `http://127.0.0.1:7100/manifest.json`. Dans l'application : **Addons**, collez cette adresse, **Ajouter**. Guide complet : `docs/addon-local-library.md`.

## Ce qu'il fait
| Endpoint | Rôle |
|---|---|
| `GET /manifest.json` | manifeste (`com.immersion.local`, ressources `catalog`, `meta`, `stream`, `subtitles`) |
| `GET /catalog/movie/local.json` | un titre par fichier vidéo du dossier |
| `GET /meta/movie/{id}.json` | fiche (titre, année, poster) |
| `GET /stream/{type}/{id}.json` | source `url` → `http://127.0.0.1:{port}/media/{id}` ; accepte `local:…` et `anilist:<n>` |
| `GET /subtitles/{type}/{id}.json` | sous-titres voisins de la vidéo |
| `GET /media/{id}` | le fichier, **avec `Range`** (seeking) : 206, `Content-Range`, 416 hors bornes |

Les fichiers sont servis **uniquement par identifiant** de l'index (jamais par chemin demandé par le client).

### Scan et noms
* Extensions : `mp4 m4v mkv webm mov avi ogv`. **Non récursif par défaut** (`max_depth = 1`) ; fichiers cachés (`.xxx`) ignorés.
* Titre : le nom du fichier nettoyé (sans `[groupe]`, `{tag}`, `(…)`, ni étiquettes de qualité) ; année tirée de `(2001)` ou de `.2001.`. L'identifiant est un hachage stable du chemin relatif.
* **Lien avec le catalogue AniList de l'application** : l'écran « Sources » interroge les addons avec `anilist:<id>`. Pour qu'un fichier apparaisse pour un titre : mettez `anilist-<id>` dans le nom (`[anilist-1535] Death Note - 01.mkv`) ou ajoutez `1535 = "fichier.mkv"` dans la table `[anilist]` de `config.toml`. Sans lien, le fichier est visible dans le catalogue de l'addon mais pas dans « Sources » d'un titre AniList. Aucun appariement automatique par titre (pas de requête réseau de l'addon).

### Sous-titres
Fichiers voisins : `<nom>.<langue>.srt|ass|ssa|vtt` (par ex. `Film.ja.srt`, `Film.en.srt`, `Film.jpn.ass`), à côté de la vidéo ou dans un sous-dossier `subs/`. Langues reconnues : `ja/jpn/jp`, `en/eng`, `fr/fre/fra`, tout code de 2-3 lettres ; sans langue : `und`. L'application convertit l'ASS en WebVTT (perte des styles).

### Posters
Une image extraite de la vidéo avec **`ffmpeg`** (si installé), à la première demande, mise en cache (`cache_dir`). Sans `ffmpeg` : pas de poster, tout le reste fonctionne.

## Limites (honnêtes)
* **Jellyfin et Plex ne sont pas pris en charge** : `jellyfin_url`, `plex_url`… sont **refusés** par la configuration (erreur explicite) plutôt qu'ignorés. Seul un dossier local est servi.
* Pas d'appariement automatique avec AniList, pas de découpage en épisodes/saisons : un fichier = une entrée.
* La lecture dépend des codecs de la WebView : H.264/AAC (MP4) et VP8-VP9/Opus (WebM) passent ; HEVC, MKV multipistes et AVI peuvent ne pas se lire.
* Version web : ajoutez l'origine de la page dans `allowed_origins`.
* Testé sur Linux (tests automatiques). Windows : voir `docs/smoke-windows/README.md`.

## Licence
MIT (celle du dépôt). Aucune œuvre n'est fournie : les droits sur vos fichiers sont les vôtres.
