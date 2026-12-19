# Composer et les terminaux

## Composer

```powershell
okhre composer install       # branche 2 : la 2.x la plus récente
okhre composer install 2.2   # la LTS, pour un PHP antérieur à 7.2.5
```

Composer vient de `getcomposer.org`. Chaque `composer.phar` est vérifié avec le SHA-256
publié à côté de lui, et avec son `.sig`, signé par la clé *Tags* de Composer, intégrée à
Okhre. Il va dans `bin\composer\<version>\composer.phar`.

Okhre lit la version de Composer avec le PHP installé le plus récent : installez donc
d'abord une version de PHP. La branche `2` suit chaque version 2.x, si bien que sa mise à
jour peut passer à une nouvelle version mineure (de 2.11 à 2.12). `2.2` ne reçoit que les
correctifs de sécurité critiques, jusqu'au 31 décembre 2026, et le signale. Composer n'est
pas un service : il ne tourne que lorsque vous l'appelez.

## Un terminal pour un site

*Ouvrir un terminal* dans le menu … d'un site sur la page Sites, ou le bouton de terminal à
côté d'un site sur la page Commandes, ouvre Windows PowerShell dans le dossier du site.
Dans cette fenêtre, et seulement là, les `php` et `composer` d'Okhre passent en premier :
`php artisan migrate` ou `composer install` tournent donc avec le PHP du site. Rien n'est
enregistré, et l'interrupteur décrit ci-dessous n'a pas besoin d'être activé.

## `php` et `composer` dans vos terminaux

```powershell
okhre shim on          # puis ouvrez un nouveau terminal
php -v                 # dans le dossier d'un projet : le PHP de ce projet
okhre which php        # quel PHP, et pourquoi
okhre shim off
```

`okhre shim on`, ou Réglages › *Utiliser le PHP d'Okhre dans les terminaux* dans la
fenêtre, place `<racine>\bin\shim` en tête de votre propre Path et signale à Windows que
l'environnement a changé. Les terminaux ouverts ensuite y trouvent les `php.exe` et
`composer.exe` d'Okhre ; les terminaux déjà ouverts gardent leur ancien Path.
`okhre shim off` retire cette seule entrée et laisse le reste de votre Path tel qu'il
était. Rien d'autre ne change dans l'environnement.

`php` cherche sa version à partir du dossier courant en remontant, le dossier le plus
proche d'abord :

1. un site à ce dossier (son `php`) ;
2. le `[project] php` d'un `.okhre.toml` ;
3. un fichier `.php-version` (sa première ligne : `8.4`, ou `8.4.28` pour 8.4).

En dehors d'eux, il lance la version par défaut : `okhre php default 8.4`, ou *PHP hors
des sites* dans les Réglages de la fenêtre ; sinon la plus récente installée. Il tourne
avec le `php.ini` et le `conf.d` de la version, comme les sites.

`composer` tourne de la même façon sur ce PHP, avec la branche réglée par
`[composer] default` dans `etc\app.toml` (la branche `2` si rien n'est réglé), ou l'autre
branche installée quand celle-là demande un PHP plus récent. Les arguments, l'entrée, la
sortie, Ctrl+C et le code de sortie passent tels quels. Le shim ajoute environ 15 ms à
`php -v` et 40 ms à `composer --version`.

Les processus et tâches planifiées d'un site trouvent eux aussi le shim en tête de leur
Path, qu'il soit activé ou non.

## Avec un autre PHP sur votre PC

Windows lit le Path de la machine avant le vôtre : un `php` ou un `composer` qui y figure
est donc toujours trouvé en premier. Okhre le laisse en place : `okhre shim status` et les
Réglages de la fenêtre le nomment. Vos sites, processus et tâches planifiées utilisent
quand même le PHP d'Okhre.

Pour utiliser les `php` et `composer` d'Okhre dans un seul terminal, le shim activé ou
non, sans rien enregistrer :

```powershell
$env:Path = 'C:\Okhre\bin\shim;' + $env:Path
```

Dans une invite de commandes : `set "PATH=C:\Okhre\bin\shim;%PATH%"`.
