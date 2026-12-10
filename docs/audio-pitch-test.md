# Test audio / ralentissement avec conservation de la hauteur

## Statut — lire d'abord
| Partie | Statut |
|---|---|
| **Mesure objective de la hauteur** (FFT du son réellement émis par le moteur web), 2 codecs, 1.0× / 0.75× / 0.5× | **FAIT**, en conteneur (résultats ci-dessous) |
| **Écoute humaine** : voix naturelle, effet « chipmunk »/« démon », limite de qualité perceptible à 0.5× | **NON FAIT** — personne n'a écouté ; aucune machine avec haut-parleurs n'était accessible |
| Vérification que la voix **descend** quand `preservesPitch = false` | **NON CONCLUANT** : le moteur n'émet aucun son dans ce cas (voir « Constat ») |
| Test sur machine personnelle / Windows | **NON FAIT** (voir `docs/smoke-windows/README.md`) |

CA4 (« au moins deux codecs, avec la machine utilisée ») est donc **couvert pour la mesure objective, pas pour l'écoute subjective**.
Ne pas citer ce document comme preuve que la voix « sonne naturelle » : ce n'est pas mesuré.

## Machine et méthode
* Conteneur Linux (noyau 6.18, sans carte son) ; moteur : **WebKitGTK 2.52.6** (`webkit2gtk-4.1`, celui de la
  coquille Tauri sous Linux), GStreamer (paquets Ubuntu 24.04 : `plugins-good`, `plugins-bad`, `libav`).
* Le **binaire réel** de l'application est lancé (`tauri-driver`), navigué vers une page de test avec un élément `<video>`
  (même moteur et même pipeline que le lecteur de l'application, hors interface).
* Le son va vers un **PulseAudio « null sink »** (`cap`) ; `parecord` enregistre le moniteur ; on mesure par FFT la fréquence dominante
  sur la fenêtre de 2 s la plus forte (`scripts/audio_pitch_linux.py`, `scripts/run_audio_pitch_linux.sh`).
* Signaux (synthétiques, 14 s, 48 kHz) : sinus 440 Hz ; « voix-like » = fondamentale 120 Hz + 8 harmoniques (1/k).
  Codecs : **Opus (WebM)** et **AAC (MP4)**, tels qu'on les trouve dans les flux vidéo.
* `playbackRate` ∈ {1.0, 0.75, 0.5} avec `preservesPitch = true` ; puis `false` à 0.75 et 0.5.
* Les captures d'écran de réglages demandées n'ont pas de sens ici (pas d'interface de réglage : la propriété est posée
  par le code). La trace complète est dans `docs/audio/results.json`.

## Résultats (`preservesPitch = true`)
| Flux | Vitesse | Hauteur attendue | Mesurée | Énergie dans le pic (±25 Hz) | RMS |
|---|---|---|---|---|---|
| Opus, sinus 440 | 1.0× / 0.75× / 0.5× | 440 Hz | **440.0 / 440.0 / 440.0 Hz** | 1.00 / 1.00 / 1.00 | 1774 / 1774 / 1775 |
| AAC, sinus 440 | 1.0× / 0.75× / 0.5× | 440 Hz | **440.0 / 440.0 / 440.0 Hz** | 1.00 / 1.00 / 1.00 | 1768 / 1776 / 1780 |
| Opus, voix-like 120 | 1.0× / 0.75× / 0.5× | 120 Hz | **120.0 / 120.0 / 120.0 Hz** | 0.657 / 0.650 / 0.650 | 6278 / 6271 / 6272 |
| AAC, voix-like 120 | 1.0× / 0.75× / 0.5× | 120 Hz | **120.0 / 120.0 / 120.0 Hz** | 0.653 / 0.647 / 0.647 | 6276 / 6274 / 6265 |

Lecture : la hauteur ne bouge pas à 0.75× ni à 0.5×, pour les deux codecs ; l'horloge média avance bien au rythme demandé
(0.75× : 4.18 s de média en ≈ 5.5 s ; 0.5× : 2.89 s). L'énergie hors du pic ne change pas par rapport à 1.0× (0.657 → 0.650) : **aucun artefact
mesurable** (bandes latérales, modulation) sur ces signaux. Limite : ce sont des signaux périodiques stationnaires ; la parole réelle
(transitoires, consonnes) peut produire des artefacts de l'algorithme de recouvrement (scaletempo) que ces mesures **ne voient pas** — d'où
la nécessité de l'écoute humaine.

## Constat : `preservesPitch = false`
Avec `preservesPitch = false` et un débit ≠ 1, **WebKitGTK n'émet aucun son** (RMS enregistré = 0.0 sur 2 essais, les deux codecs, les deux signaux)
alors que l'horloge média avance. On ne peut donc pas « confirmer que la voix descend ». L'application n'utilise **jamais**
`preservesPitch = false` (toujours `true`), donc l'utilisateur n'est pas touché ; mais si une option « changer la hauteur » était ajoutée,
elle ne fonctionnerait pas sous Linux avec ce moteur. À vérifier sur WebView2 (Windows) et WKWebView (macOS).

## Procédure d'écoute humaine (à faire, résultats à consigner ici)
Machine avec haut-parleurs/casque. Prendre un extrait de **dialogue japonais** (15 s) en AAC (MP4) puis en Opus (WebM) ;
dans l'application, régler la vitesse et noter, par OS et par codec :

| Vitesse | `preservesPitch` | À noter |
|---|---|---|
| 1.0× | true | qualité de référence |
| 0.75× | true | voix naturelle ? « chipmunk » (aigu) / « démon » (grave) / écho, « flottement » ? |
| 0.5× | true | **à partir de quelle vitesse la dégradation devient audible** (limite acceptable) |
| 0.75× | false (console du webview : `document.querySelector('video').preservesPitch=false`) | la voix descend-elle ? (attendu : oui) |

Résultats : _à compléter — machine, OS, version du moteur, date, observateur_.
