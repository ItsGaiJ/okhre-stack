# MySQL

```powershell
okhre mysql install 8.4    # sans version : la branche LTS la plus récente
okhre service on mysql-8.4 # le lancer maintenant et avec l'agent
okhre db create shop
okhre db env shop          # hôte, port, base, utilisateur, mot de passe et URL
```

## Versions

Chaque branche de MySQL (`8.4`, `9.7`, `26.10`) a son propre emplacement, avec son port
(15306 pour la première) et son dossier de données, `data\mysql\8.4\`, si bien que
plusieurs peuvent tourner côte à côte. Okhre lit les versions dans les étiquettes de
version du dépôt GitHub de MySQL (`mysql/mysql-server`), et télécharge chaque build et sa
signature GPG depuis `cdn.mysql.com`. Chaque build est vérifié avec cette signature et la
clé de MySQL, intégrée à Okhre ; un build qui échoue à la vérification est supprimé et rien
n'est installé.

Okhre sait combien de temps chaque branche reçoit des correctifs. Une branche plus récente
que celles qu'il connaît est une branche Innovation. Installer une branche Innovation ou
8.0 affiche un avertissement, et la fenêtre marque chaque branche *LTS* ou *Innovation*.

Quand les serveurs de MySQL refusent le téléchargement, téléchargez le zip sur le site de
MySQL et installez-le avec `okhre mysql install --file mysql-8.4.11-winx64.zip`. Il est
vérifié avec le `.asc` enregistré à côté de lui, sinon avec celui que le CDN sert pour
cette version.

## Réglages et premier démarrage

Au premier démarrage, Okhre écrit une seule fois `etc\mysql\8.4\my.ini` ; vous pouvez le
modifier librement. Il écrit aussi `conf.d\00-okhre.cnf` à chaque démarrage, avec le port,
`bind-address = 127.0.0.1`, le X Protocol désactivé et les dossiers. MySQL tourne avec
`00-okhre.cnf`, qui inclut d'abord `my.ini` : ce sont donc les clés d'Okhre qui
l'emportent.

Okhre prépare ensuite le dossier de données. `root` n'a pas de mot de passe et peut se
connecter en TCP (`root@127.0.0.1`), comme le fait un projet. Le journal de MySQL lui-même
est `logs\mysql-8.4-error.log`, que `okhre logs mysql-8.4` suit.

## Bases de données

```powershell
okhre db list
okhre db create shop
okhre db env shop
okhre db open shop --with heidisql   # ou dbeaver, tableplus
okhre db drop shop                   # vous demande de taper le nom
```

Les noms utilisent `a-z`, `0-9` et `_`. `--mysql 8.4` choisit la version quand plusieurs
sont installées. MySQL doit être en marche.

`okhre db open` ouvre la base dans HeidiSQL ou DBeaver, déjà connecté. On ne peut pas
indiquer à TablePlus quelle base ouvrir : il se lance seulement.

Dans la fenêtre, le menu … de MySQL sur la page Services propose *Bases de données*, pour
créer et supprimer des bases, voir les infos de connexion de chacune et l'ouvrir dans
HeidiSQL, DBeaver ou TablePlus quand ils sont installés.

Okhre n'écrit jamais le `.env` de votre projet : copiez les infos de connexion depuis
`okhre db env` ou la fenêtre.

## Mises à jour et retour en arrière

Une mise à jour vérifie d'abord que le lecteur a la place pour une copie des données (leur
taille plus 10 %). Elle arrête MySQL, copie `data\mysql\8.4\` dans
`data\mysql\8.4.before-<version>\`, puis lance le nouveau build, qui met les données à
niveau ; cela peut prendre plusieurs minutes. Quand le nouveau build ne démarre pas, la
copie est remise en place et l'ancien build tourne à nouveau. Les données du démarrage
raté sont gardées dans `8.4.failed-<version>\`.

`okhre mysql rollback 8.4` arrête MySQL, remet la copie en place et lance le build
précédent. Les données écrites depuis la mise à jour sont gardées dans
`8.4.after-<version>\`.

Okhre ne supprime jamais ces dossiers de lui-même, sauf la copie `before-` quand le
retour en arrière qu'elle permettait n'est plus possible.
`okhre mysql remove 8.4 --delete-data` les supprime tous avec les données, après que vous
avez tapé la version.
