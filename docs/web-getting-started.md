# Version web — prise en main

L'interface web minimale (`web/app/`, JavaScript sans framework ni étape de build lourde) fait tourner le **même noyau** que le desktop, compilé en WebAssembly. Toutes les actions passent par `invoke(commande, json)` (`crates/web`). **Aucune requête réseau n'est émise au chargement** : tout contact avec un service tiers (AniList, un addon, l'hôte du dictionnaire) suit une action explicite (C1) ; il n'y a ni télémétrie, ni proxy (C5).

## Lancer
```bash
node scripts/build_web.mjs --dev --opt        # voir docs/dev-setup.md (wasm-opt, clés)
python3 -m http.server 8080 --directory web/dist
```
Ouvrir `http://localhost:8080/` (OPFS exige un contexte sécurisé : `localhost` ou `https`). Le build `--dev` affiche un bandeau rouge (clé de licence de développement) ; un build de release exige `IMMERSION_LICENSE_PUBLIC_KEY`.

## Les quatre écrans
1. **Découvrir** — bouton « Charger les tendances » ou recherche : grille d'affiches AniList. Un clic ouvre la fiche, puis « Regarder ».
   ![Découvrir](web/discover.png)
2. **Sources** — les sources proposées par vos addons ; les sources qui n'ont pas d'adresse directe (seulement un `infoHash`) sont grisées avec la raison : elles ne se lisent que dans l'application de bureau.
   ![Sources](web/sources.png)
3. **Lecteur** — `<video>` du navigateur ; sous-titres en WebVTT (l'ASS est converti avec perte : texte et minutage seulement).
   ![Lecteur](web/player.png)
4. **Dictionnaire** — installation (gratuite, à votre demande), puis recherche d'un mot.
   ![Dictionnaire](web/dictionary.png)

Et deux écrans de gestion : **Addons** (ajout par URL de manifeste, activation, suppression ; l'addon doit autoriser CORS)
![Addons](web/addons.png)
et **Soutenir** (texte de soutien volontaire, achat simulé, activation d'une clé, liste des fonctions Supporter).
![Soutenir](web/support.png)

## Tests
`web/tests/web-e2e.mjs` (Playwright, Chromium et Firefox ; job CI `web-e2e`) : installation d'un addon factice, catalogue AniList factice, clic sur l'affiche → sources → lecture d'un fichier de test, installation d'un dictionnaire factice, recherche d'un mot, texte C4 visible ; aucune requête avant action ; dictionnaire de 219 330 entrées non réécrit par l'ajout de flashcards. Captures : `SHOTS_DIR=docs/web`.
Limites : voir `web-limitations.md`.
