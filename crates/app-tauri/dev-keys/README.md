# ⚠ CLÉS DE DÉVELOPPEMENT — NE JAMAIS LIVRER

Ces fichiers (y compris les clés **secrètes**, volontairement publiques ici) ne servent qu'aux builds locaux/CI de test
compilés avec `--features dev-keys`. N'importe qui peut forger une licence ou une mise à jour signée pour un build `dev-keys`.
Un build de release **ne doit pas** activer cette feature : sans `IMMERSION_LICENSE_PUBLIC_KEY` et
`IMMERSION_UPDATER_PUBLIC_KEY`, `build.rs` fait échouer la compilation. L'application affiche un bandeau
« BUILD DE DÉVELOPPEMENT » quand elle a été construite avec ces clés.
