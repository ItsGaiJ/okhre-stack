# Les sites

Un site est un dossier de projet qu'Okhre sert. La fenêtre les appelle des sites, et les
commandes `okhre project` des projets.

![La page Sites](images/sites.png)

## Ajouter un site

Dans la fenêtre, *Ajouter un site* sur la page Sites ouvre un formulaire. Choisissez le
dossier du site avec *Parcourir…*, ou tapez son chemin et appuyez sur Entrée : le reste
est rempli à partir du dossier, à savoir le nom, le preset, la racine web, la version de
PHP, les domaines et HTTPS. Chaque champ peut être modifié, et les problèmes s'affichent
sous le champ qu'ils concernent.

Dans un terminal :

```powershell
okhre project add D:\work\shop
```

La commande devine le preset, la version de PHP et un domaine en `.test`, sauf si
`--preset`, `--php` ou `--domain` les donnent, puis affiche les adresses du site. Le site
est servi aussitôt sur sa propre adresse `http://localhost:<port>`. Son domaine répond une
fois qu'il est dans le fichier hosts ; voir [Domaines et HTTPS](domains-and-https.md).

`okhre project open shop`, ou le bouton *Ouvrir* d'un site dans la fenêtre, ouvre le
premier domaine du site une fois que le fichier hosts le contient, sinon son adresse
`localhost`.

Une version de PHP ne tourne que tant qu'un site activé l'utilise, et nginx que tant qu'un
site est activé. Un dossier sans fichier `.php` à son premier niveau est ajouté comme site
statique, qui n'a pas besoin de PHP ; `--preset php` ou le champ *Preset* du formulaire
change cela.

Pour lancer Composer, Artisan ou toute autre commande pour un site, *Ouvrir un terminal*
dans son menu … ouvre PowerShell dans son dossier ; voir
[Composer et les terminaux](composer-and-terminals.md#un-terminal-pour-un-site).

## Le fichier du projet

Chaque site est un fichier, `etc\projects\<id>.toml`, que `okhre project add` écrit. Vous
pouvez le modifier à la main, puis lancer `okhre reload` :

```toml
name = "shop"
path = "D:/work/shop"
preset = "laravel"
docroot = "public"         # dans path ; "" est le dossier lui-même
php = "8.4"
domains = ["shop.test"]
tls = true
enabled = true
local_port = 15101         # http://localhost:15101, attribué par Okhre entre 15100 et 15299
```

`group` (affiché dans la fenêtre ; par défaut, le nom du dossier parent) et `proxy_port`
(pour le preset `proxy`) sont facultatifs. Un chemin qui contient `$ ; { } " ' #` est
refusé, car nginx lirait ces caractères comme sa propre syntaxe : renommez le dossier. Un
fichier qui contient une erreur ne rend invalide que ce site, et `okhre project list` dit
pourquoi.

## Les presets

| Preset | Sert |
| --- | --- |
| `laravel`, `symfony` | `public` comme racine web ; tout chemin inconnu va à `index.php`. |
| `wordpress` | Un dossier WordPress. |
| `php` | Du PHP simple. |
| `static` | Des fichiers seulement, sans PHP. |
| `proxy` | Transmet chaque requête à `127.0.0.1:<proxy_port>`. |
| `custom` | Statique, pour vos propres extraits nginx. |

Un fichier `etc\templates\<nom>.conf.j2` ajoute un preset, ou remplace un preset intégré
du même nom.

## Vos propres directives nginx

Pour ajouter des directives nginx tout en gardant le preset, placez-les dans
`etc\projects\<id>.d\` :

- `server.conf`, dans `server {}` ;
- `locations.conf`, après le `location /` du preset ;
- `php.conf`, dans la location PHP.

Chaque modification passe d'abord par `nginx -t` : un extrait cassé laisse la
configuration en cours intacte, et l'erreur indique le fichier et la ligne.

`okhre project eject <id>` écrit toute la configuration qu'Okhre a faite pour le site dans
`etc\projects\<id>.nginx.conf`, qui est alors utilisée telle quelle.
`okhre project uneject <id>` revient au preset.

## Les ports

Chaque site a son propre `local_port`, entre 15100 et 15299. Quand un autre programme
écoute dessus, le site n'est servi que sur ses domaines, et `okhre project list` nomme ce
programme. Okhre ne déplace pas le port à votre place ; il le reprend au prochain
`okhre reload` une fois qu'il est libre.

## Désactiver un site, et le retirer

`okhre project disable <id>` arrête de servir un site, et `enable` le sert à nouveau ; une
version de PHP qui n'a plus aucun site activé s'arrête. Désactiver un site arrête aussi
ses [processus](processes-and-schedules.md), et l'activer lance ceux qui sont réglés pour
démarrer avec lui.

`okhre project remove <id>`, ou *Supprimer* dans le menu … du site, oublie le site et
supprime son certificat. Son dossier, ses extraits et sa configuration éjectée restent sur
le disque.
