# Sécurité

Pour signaler une vulnérabilité, **n'ouvrez pas d'issue publique** : utilisez l'onglet *Security* → *Report a vulnerability* de ce dépôt (signalement privé).

Principes du projet : aucune télémétrie, aucune requête réseau sans action explicite de l'utilisateur, aucun backend ni proxy, licences vérifiées hors ligne (Ed25519). Les clés de production ne sont **jamais** dans le dépôt (elles sont injectées au build par des secrets) ; les fichiers `crates/app-tauri/dev-keys/DEV_*` sont des clés de développement **volontairement publiques**, à ne jamais utiliser en production.
