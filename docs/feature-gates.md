# Feature gates (Supporter)

`licensing::Feature` has **six** variants (an earlier worry that only one existed was unfounded;
the audit below was done on the code, `Feature::ALL`). All are gated by the same
`FeatureGate::is_enabled`: *active* licence ⇒ on. A licence that is absent, invalid or past its
expiry (monthly: plus 3 days of grace) ⇒ off. **Basic features (`CORE_FEATURES`) are never gated.**

## Audit

### Before iteration 2 (state at the end of iteration 1)
| Variant | Status then |
|---|---|
| `MultipleProfiles` | **absente** — declared only; no profile concept in the code |
| `DetailedStats` | **absente** |
| `AnkiExport` | **absente** |
| `CloudSync` | **absente** |
| `AdvancedStreamFilters` | **stub** — one substring filter in a command |
| `EarlyAccess` | **absente** |

This was the regression to fix; it is fixed in iteration 2 (`DetailedStats` was renamed `ImmersionStats`).

### Après l'itération 3 (état courant)
Statuts autorisés : `fonctionnelle`, `bêta`, `interface`, `reportée`, `absente`.

| `Feature` (key) | Fonctionnalité utilisateur | Statut | Verrouillé (sans licence) | Où | Tests |
|---|---|---|---|---|---|
| `MultipleProfiles` (`multiple_profiles`) | Profils ; bibliothèque, flashcards, stats, préférences isolés | fonctionnelle | un seul profil (Default) | `core/src/profiles.rs` | `profiles_locked_then_unlocked_and_isolated`, `the_library_is_scoped_by_profile`, `a_lapsed_licence_falls_back_to_the_default_profile` |
| `ImmersionStats` (`immersion_stats`) | Graphes 7/30/90 j, séries en cours | fonctionnelle | totaux bruts (la collecte reste active) | `core/src/stats.rs` | `stats_aggregate_ten_minutes_and_five_words`, `stats_without_a_licence_show_raw_totals_only` |
| `AnkiExport` (`anki_export`) | **Export Anki CSV avec tags avancés** (`jlpt::N`, série, tags conservés) et **import CSV enrichi** (mapping de colonnes, doublons, fusion, tags) | fonctionnelle (CSV). **Export APKG natif avec médias : `reportée`** | refusés (`supporter_feature:anki_export`) | `core/src/anki.rs` | `anki_export_and_import_roundtrip`, `anki_is_locked_without_a_licence`, `supporter_anki_import_maps_columns_merges_and_keeps_tags` |
| `CloudSync` (`cloud_sync`) | Écran Synchronisation, URL + jeton | **interface** (`NoopCloudSync`, aucun backend) | « Configurer » ouvre Soutenir | `core/src/cloud.rs` | `cloud_sync_is_an_interface_with_a_noop_default` |
| `AdvancedStreamFilters` (`advanced_stream_filters`) | Filtres résolution/codec/langue/source, tri | fonctionnelle | tri par qualité seul | `core/src/stream_filters.rs` | `filters_reduce_the_list_and_show_all_restores_it`, `without_a_licence_only_the_default_quality_sort_applies` |
| `EarlyAccess` (`early_access`) | Fonctions expérimentales (badge) | fonctionnelle (flags ; 1 fonction : lecteur compact) | flags `supporter_only` off | `core/src/flags.rs` | `supporter_only_flags_follow_the_licence_and_env_flags_follow_the_environment` |
| `GrammarAnalysis` (`grammar_analysis`) | Analyse de la phrase au clic : segmentation, furigana, nature, structures (N5→N1) | **bêta** — approximative, signalée dans l'application par un badge « Bêta » et une note (segmentation par dictionnaire + déconjugaison, pas un analyseur morphologique ; dette) | le clic montre le mot (gratuit) mais pas la phrase ni les structures | `core/src/grammar.rs` | `sentence_analysis_is_supporter_only_and_local`, `grammar_structures_are_detected_with_a_jlpt_level`, `deconjugation_finds_dictionary_forms` |
| `ImmersionGoals` (`immersion_goals`) | Objectifs (minutes / épisodes / mots ; jour / semaine / mois), progression, projection, série, notice douce | fonctionnelle | stats brutes seulement ; section « Objectifs » verrouillée | `core/src/goals.rs` | `goals_are_locked_without_a_licence_and_raw_stats_remain`, `goal_progress_projection_streak_and_notices`, `monthly_period_bounds_are_calendar_months` |
| *(Shadowing)* | Répétition de phrases avec enregistrement | **reportée** à l'itération 4 — pas de variante `Feature` tant qu'elle n'existe pas | — | — | — |

Tests transverses (toutes les variantes, verrouillé/déverrouillé) : `ca3_*`, `ca9_*`, `within_the_three_day_grace_period_*`,
`ca10_*` (`core/tests/supporter_features.rs`) ; cohérence docs/UI/CGU : `core/tests/docs_consistency.rs`.

## Gratuit pour toujours (C3) — jamais derrière une licence
Lecture, sous-titres, sous-titres bilingues, bibliothèque locale, catalogue de métadonnées, dictionnaire au clic
(**et son installation en un clic**), ralentissement conservant la hauteur, boucle A-B, **et la sauvegarde/restauration
des données de l'utilisateur** :

| Droit de l'utilisateur | Fonction gratuite | Valeur ajoutée Supporter |
|---|---|---|
| Sortir ses flashcards | export **CSV brut** (mot, lecture, sens, phrase, série, timestamp, JLPT, tags) et export **JSON** (format documenté `immersion-flashcards` v1) | export **Anki** avec mise en forme et tags avancés ; APKG (reportée) |
| Les récupérer | import/restauration **CSV brut et JSON** (idempotent : les doublons sont ignorés) | import **enrichi** : mapping de colonnes, fusion, doublons, tags conservés |

Justification : la sauvegarde brute est un droit de l'utilisateur sur ses propres données (C3). Retenir ces données
derrière un paywall serait une prise d'otage. La mise en forme avancée pour Anki est la valeur ajoutée.
Tests : `a_free_user_backs_up_wipes_and_restores_five_flashcards_intact`, `backup_formats_are_documented_and_reject_garbage`,
`ca14_with_an_expired_licence_the_users_own_data_and_basics_stay_free`.

## Notes and trade-offs
* **Corrigé en itération 3** : l'import n'est plus verrouillé avec l'export ; la sauvegarde brute (CSV/JSON) est gratuite.
* **Stats collection is never gated**; only the detailed view is. A user who subscribes later sees
  their full history.
* **Sync token** is stored as-is in the local database until a real backend exists (no backend now).
* **Flags** (`core/src/flags.rs`) are separate from the Supporter gate: `supporter_only`
  (needs `EarlyAccess`), `dev_only` (`IMMERSION_FLAG_<NAME>=1`), `all` (progressive rollout).
