# Guide : tester avec l'addon « Ma bibliothèque »

Cet addon est un projet **séparé** (`addons/local-library/`), non préinstallé ; il sert **vos** fichiers vidéo. Voir son `README.md` pour le détail. Ce guide décrit le parcours de test.

## 1. Préparer un dossier
Créez un dossier (par ex. `C:\Videos\Test`) avec **au moins une vidéo que vous avez le droit de lire**, de préférence en japonais, MP4 H.264/AAC (le plus compatible) ou WebM. À côté, ajoutez des sous-titres de même nom :
```
Mon film.mp4
Mon film.ja.srt      (japonais)
Mon film.en.srt      (anglais, pour le mode bilingue)
```
Pour qu'il apparaisse sous « Sources » d'un titre AniList, nommez-le `[anilist-<id>] Mon film.mp4` (l'identifiant est dans l'URL d'AniList : `anilist.co/anime/1535` → `1535`), ou ajoutez le lien dans `config.toml` (`[anilist]`).

## 2. Lancer l'addon
```powershell
cd C:\Mirukana
copy addons\local-library\config.example.toml config.toml     # éditez library_path
cargo run -p addon-local-library --bin local-library-addon -- config.toml
```
Attendu : « N video file(s) found », puis `http://127.0.0.1:7100/manifest.json`. Laissez la fenêtre ouverte.

## 3. L'installer dans l'application
**Addons** → collez `http://127.0.0.1:7100/manifest.json` → **Ajouter**. Attendu : « Ma bibliothèque (local) installé ».

## 4. Parcours
1. **Découvrir** → ouvrez le titre AniList dont l'identifiant figure dans le nom du fichier → **Regarder** : la source « Bibliothèque locale » apparaît avec le nom du fichier.
2. **Lire** : image, **son**, le curseur permet de **se déplacer** dans la vidéo (seeking : l'addon sert les plages `Range`).
3. **Sous-titres** : japonais et anglais proposés ; mode bilingue.
4. **Dictionnaire** : cliquez un mot japonais d'un sous-titre → popup lecture et sens. Sauvegardez le mot, puis exportez en CSV (gratuit).
5. Coupez l'addon (Ctrl+C) : la source disparaît ou échoue proprement, l'application ne plante pas.

## 5. Si ça ne marche pas
* « Ajouter » échoue : l'addon n'est pas lancé, ou le port 7100 est pris (changez `port` dans `config.toml` et l'URL).
* Aucune source sous le titre : le nom du fichier ne contient pas `anilist-<id>` (ou l'identifiant ne correspond pas au titre ouvert).
* La vidéo ne se lance pas : codec non pris en charge par la WebView (essayez un MP4 H.264/AAC).
