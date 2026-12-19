# Versions de PHP et Xdebug

## Installer une version

```powershell
okhre php available        # ce que propose php.net, avec l'état du suivi de chaque version
okhre php install 8.4      # le dernier correctif de 8.4 ; ou un correctif précis comme 8.4.29
okhre php list             # ce qui est installé
```

PHP vient de php.net (x64, non thread-safe) et il est vérifié avec le SHA-256 que php.net
publie. php.net n'en publie pas pour les anciens correctifs : ceux-là demandent
`--unverified`. La page Versions de la fenêtre fait de même. Les mises à jour, les retours
en arrière et les builds ajoutés à la main sont décrits dans
[Installer, mettre à jour et revenir en arrière](versions.md).

## Comment les sites l'utilisent

Chaque site nomme sa version de PHP, et une version ne tourne que tant qu'un site activé
l'utilise. Devant les processus `php-cgi` de chaque version, Okhre confie chaque requête à
un processus libre, et en lance d'autres quand tous sont occupés, jusqu'à `max`. Les
processus en trop s'arrêtent après une période d'inactivité. Un script PHP qui appelle son
propre site ne reste pas bloqué tant qu'un processus est libre. De nouveaux réglages ou un
nouveau build s'appliquent une fois les requêtes en cours terminées, sans en perdre
aucune.

`okhre php set` modifie les processus d'une version dans `etc\app.toml`, en gardant ses
commentaires, et les applique aussitôt :

```powershell
okhre php set 8.4 --min 2 --max 8 --idle 300
okhre php set 8.4 --run       # garder 8.4 lancé sans site ; --no-run l'annule
```

Les clés sont listées sous [`[php."8.4"]`](root-folder.md#etcapptoml). Dans la fenêtre,
une version de la page Versions propose *Modifier* pour ses processus, et *Autoriser sans
site*, qui place la version sur la page Services avec un interrupteur qui la garde lancée.

## php.ini

Le `etc\php\8.4\php.ini` de chaque version est créé une seule fois, à partir de son
`php.ini-development`, avec curl, exif, fileinfo, gd, intl, mbstring, mysqli, openssl,
pdo_mysql, pdo_sqlite, sodium, sqlite3 et zip activés quand le build les contient. Ensuite,
il vous appartient, et Okhre ne le réécrit jamais.

`conf.d\00-okhre.ini`, lu après lui et réécrit quand il le faut, règle `extension_dir` et
les dossiers temporaires, d'envoi de fichiers et de sessions. Pour changer l'un d'eux,
ajoutez dans ce `conf.d` un fichier qui se classe après lui, comme `90-mine.ini`.

## Xdebug

```powershell
okhre php xdebug 8.4 on --unverified
okhre php xdebug 8.4 off
```

Le premier `on` télécharge le Xdebug le plus récent que php.net a construit pour cette
version, dans `bin\pecl\xdebug\`. php.net ne publie pas de somme de contrôle pour lui,
d'où `--unverified` ; la fenêtre demande avant ce téléchargement. Les processus de la
version redémarrent avec Xdebug une fois leur requête en cours terminée, et `off` le
décharge en gardant le téléchargement pour la prochaine fois.

Une requête lance le débogage avec le cookie, la valeur GET ou la valeur POST
`XDEBUG_TRIGGER`, tant que votre éditeur écoute sur 127.0.0.1:9003.

## PHP hors des sites

La commande `php` de vos terminaux suit la version de chaque projet ; hors des projets,
elle lance `okhre php default`. Voir [Composer et les terminaux](composer-and-terminals.md).
