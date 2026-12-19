# Référence des commandes

Lancez `okhre` dans le dossier racine (`.\okhre` dans PowerShell), ou ajoutez ce dossier à
votre Path. `okhre help <commande>` décrit chaque commande et ses options, en anglais,
comme toutes les réponses d'`okhre`. Les commandes qui acceptent `--json` affichent le
résultat brut au lieu d'un tableau.

Le dossier racine est celui où se trouve `okhre.exe`, sauf si `--root` ou la variable
d'environnement `OKHRE_ROOT` en nomme un autre. Les codes de sortie sont listés dans
[En cas de problème](troubleshooting.md#codes-de-sortie).

## Agent et services

| Commande | Effet |
| --- | --- |
| `okhre agent run [--root DIR]` | Fait tourner l'agent dans cette console ; Ctrl+C arrête tout. |
| `okhre agent start [--root DIR]` | Lance l'agent en arrière-plan. |
| `okhre agent stop` | Arrête chaque service, puis l'agent, même un agent d'une autre version d'Okhre. |
| `okhre status [--json]` | Service, état (`running, busy` pour un processus PHP qui traite une requête), identifiant de processus, port, redémarrages, durée de fonctionnement ; puis les requêtes qui attendent un processus PHP, et ce qui empêche un service de tourner ou d'avoir son port. |
| `okhre start \| stop \| restart <nom>` | Un service (`php84-2`, `shop/queue`), un groupe (`php84`) ou `all`. |
| `okhre reload` | Relit `etc\app.toml` et les fichiers des projets, et les applique sans tout redémarrer. |
| `okhre logs <service> [-n 100] [-f] [--json]` | Les dernières lignes du journal d'un service, chacune avec sa date et son heure selon l'horloge de cet ordinateur ; `-f` continue de le suivre. Le journal de nginx comprend les lignes de son `error.log` et de son `access.log`. |
| `okhre service on \| off <nom>` | `mysql-8.4`, `redis-8.12`, `mailpit`, `rustfs` ou `php84` (`mysql` ou `redis` seul quand une seule version est installée) : le lance maintenant et avec l'agent, ou l'arrête et le garde arrêté. Règle `run` dans `etc\app.toml`. |
| `okhre doctor [--json]` | Vérifie sur le PC ce qui pose le plus souvent problème ; voir [okhre doctor](troubleshooting.md#okhre-doctor). Ne change rien. |
| `okhre update [--json]` | Votre version, la version publiée la plus récente et sa page ; voir [Mettre à jour Okhre](install.md#mettre-à-jour-okhre). Ne télécharge rien. |

## Sites

| Commande | Effet |
| --- | --- |
| `okhre project add <dossier> [--id] [--preset] [--php] [--domain]...` | Ajoute un dossier comme site et affiche ses adresses ; ce qui n'est pas donné est deviné. |
| `okhre project list \| show <id> [--json]` | Les sites avec leur état, leur preset, leur version de PHP, leur adresse et leur dossier. |
| `okhre project enable \| disable <id>` | Sert un site ou arrête de le servir ; une version de PHP qui n'a plus aucun site activé s'arrête. |
| `okhre project remove <id>` | Oublie un site ; son dossier, ses extraits et sa configuration éjectée restent sur le disque. |
| `okhre project eject \| uneject <id>` | Passe du preset à un `<id>.nginx.conf` modifié à la main, et inversement ; voir [Les sites](sites.md#vos-propres-directives-nginx). |
| `okhre project open <id>` | Ouvre la première adresse du site dans le navigateur par défaut. |
| `okhre project process add <id> <nom> --cmd "…" [--autostart] [--restart on-failure\|always\|never] [--cwd DIR] [--env NOM=VALEUR]...` | Ajoute un processus à un site ; voir [Les processus](processes-and-schedules.md#les-processus). |
| `okhre project process remove <id> <nom>` | Arrête un processus et le retire du site. |
| `okhre project process list <id> [--json]` | Les processus d'un site avec leur état, autostart, restart, commande, et la provenance de chacun (le site lui-même ou `.okhre.toml`). |
| `okhre project schedule add <id> "<cron>" --cmd "…"` | Ajoute une tâche planifiée à un site ; voir [Les tâches planifiées](processes-and-schedules.md#les-tâches-planifiées). |
| `okhre project schedule remove <id> <n>` | Retire la tâche planifiée numéro `n` de `schedule list`. |
| `okhre project schedule list <id> [--json]` | Les tâches planifiées d'un site avec leur numéro, leur ligne, leur dernière exécution (heure locale), leur code de sortie (`running` pendant une exécution), leur commande et leur provenance. |
| `okhre project schedule run <id> <n>` | Lance une tâche planifiée maintenant, qu'elle soit due ou non ; sa sortie va dans `<id>/schedule`. |
| `okhre project approve <id>` | Affiche les commandes du `.okhre.toml` du site, puis les laisse tourner ; voir [Partager les réglages d'un projet](sharing.md). |
| `okhre init <id> [--force] [--print] [--json]` | Écrit le `.okhre.toml` du site dans son dossier ; `--print` se contente de l'afficher. |

## Domaines et HTTPS

| Commande | Effet |
| --- | --- |
| `okhre hosts status [--json]` | Les domaines des sites qui manquent dans le fichier hosts, et les entrées restées en trop. |
| `okhre hosts sync \| clear` | Écrit les domaines dans le fichier hosts, ou retire le bloc d'Okhre ; demande les droits d'administrateur. |
| `okhre tls status [--json]` | Où se trouve l'autorité de certification, et si Windows lui fait confiance. |
| `okhre tls trust \| untrust` | Approuve l'autorité d'Okhre pour votre utilisateur Windows, ou la retire ; Windows vous demande de confirmer. |
| `okhre tls import-mkcert [--replace]` | Utilise l'autorité de mkcert à la place de celle d'Okhre. |

## PHP

| Commande | Effet |
| --- | --- |
| `okhre php list [--json]` | Les versions de PHP installées : correctif actif, autres correctifs, précédent, utilisée par, processus (`1-8`), Xdebug (sa version, ou `off`) ; `(always on)` quand `run` est réglé. |
| `okhre php available [--all] [--json]` | Ce que propose php.net, avec l'état du suivi de chaque version. |
| `okhre php install <8.4\|8.4.29> [--unverified]` | Télécharge, vérifie et enregistre PHP. Les anciens correctifs n'ont pas de somme de contrôle publiée et demandent `--unverified`. |
| `okhre php install --file <zip> [--unverified]` | Installe un zip téléchargé sur php.net, nommé comme php.net le nomme, vérifié avec le SHA-256 publié comme un téléchargement, et laissé là où il est. |
| `okhre php update <8.4> [--unverified]` | Installe le dernier correctif et passe dessus ; revient en arrière s'il ne démarre pas. L'ancien correctif reste 7 jours. |
| `okhre php rollback <8.4>` | Revient au correctif actif avant la dernière mise à jour. |
| `okhre php remove <8.4>` | Désinstalle une version qu'aucun site activé n'utilise ; les dossiers placés à la main restent sur le disque. |
| `okhre php set <8.4> [--min N] [--max N] [--idle SECONDES] [--run \| --no-run] [--json]` | Modifie les processus `php-cgi` d'une version dans `etc\app.toml` (commentaires gardés) et les applique aussitôt, sans redémarrage. `--run` garde la version lancée sans site. |
| `okhre php xdebug <8.4> on \| off [--unverified] [--json]` | Charge Xdebug dans une version de PHP ou le retire ; voir [Xdebug](php.md#xdebug). |
| `okhre php default [<8.4> \| --clear] [--json]` | La version de PHP que lance `php` hors des projets (`[php] default` dans `etc\app.toml`) ; sans argument, l'affiche. Retirer cette version efface le réglage. |

## Autres outils

| Commande | Effet |
| --- | --- |
| `okhre nginx list \| available \| install [--file <zip>] \| update \| rollback \| remove` | La même chose pour nginx, depuis ses versions GitHub ; voir [nginx](versions.md#nginx). |
| `okhre nginx use <branche> [--json]` | Choisit le nginx qui sert tous les sites (`[nginx] slot` dans `etc\app.toml`) et redémarre nginx avec cette version. |
| `okhre mysql list \| available \| install [--file <zip>] \| update \| rollback \| remove` | La même chose pour MySQL ; voir [MySQL](mysql.md). Les branches Innovation et 8.0 affichent un avertissement. `remove --delete-data` vous demande de taper la version et supprime aussi les copies laissées par les mises à jour. |
| `okhre db list \| create \| drop [--mysql 8.4] <nom>` | Les bases de données d'une version de MySQL (la seule installée quand `--mysql` est omis). Les noms utilisent `a-z`, `0-9` et `_`. `drop` vous demande de taper le nom. MySQL doit être en marche. |
| `okhre db env <nom> [--mysql 8.4]` | Affiche comment se connecter à cette base : hôte, port, base, utilisateur, mot de passe et URL. |
| `okhre db open <nom> [--with heidisql\|dbeaver\|tableplus]` | Ouvre la base dans HeidiSQL ou DBeaver, déjà connecté ; TablePlus se lance seulement. |
| `okhre redis \| mailpit \| rustfs list \| available \| install [--file <zip>] \| update \| rollback \| remove` | La même chose pour Redis (des branches comme `8.12`), Mailpit et RustFS, depuis leurs versions GitHub ; voir [Redis, Mailpit et RustFS](services.md). |
| `okhre redis \| mailpit \| rustfs env [<branche>]` | Affiche comment s'y connecter (hôte, port et URL ; pour RustFS, le point de terminaison, les clés et la région). Redis prend une branche quand plusieurs sont installées. |
| `okhre composer list \| available \| install [2\|2.2] [--file <phar>] \| update \| rollback \| remove` | La même chose pour Composer ; voir [Composer](composer-and-terminals.md#composer). `--file` prend un `composer.phar` de getcomposer.org et le `.sig` à côté de lui, sinon celui publié pour cette version. |
| `okhre rescan [--json]` | Enregistre les builds copiés à la main dans `bin\php\`, `bin\nginx\` ou le dossier `bin` d'un autre outil. |

## Terminaux

| Commande | Effet |
| --- | --- |
| `okhre shim on \| off \| status [--json]` | Place `<racine>\bin\shim` en tête de votre Path, l'en retire, ou indique s'il y est et en tête ; voir [Composer et les terminaux](composer-and-terminals.md). |
| `okhre which php \| composer [--json]` | Ce que lance `php` ou `composer` dans le dossier courant, et pourquoi. Fonctionne sans l'agent. |

## Fenêtre et installation

| Commande | Effet |
| --- | --- |
| `okhre gui` | Ouvre la fenêtre, ou ramène au premier plan celle qui est ouverte. |
| `okhre gui reset` | Supprime les réglages de la fenêtre (`%APPDATA%\Okhre Stack\gui.toml`) ; la fenêtre s'ouvre avec les valeurs par défaut. Fonctionne sans l'agent. |
| `okhre protect-folder <dossier>` | Ne laisse que vous, les administrateurs et Windows modifier un dossier et son contenu ; voir [Avec le zip](install.md#avec-le-zip). |
| `okhre uninstall [--yes] [--root DIR]` | Retire ce qu'Okhre a mis en dehors de son dossier racine, puis arrête l'agent ; voir [Retirer Okhre](removing.md). Avec `--root`, l'agent d'un autre dossier continue de tourner. Fonctionne sans l'agent. |
