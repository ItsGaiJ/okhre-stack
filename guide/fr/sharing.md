# Partager les réglages d'un projet

Un dossier de projet peut contenir un `.okhre.toml`, versionné avec le code, pour qu'ajouter
le dossier sur un autre ordinateur configure le site de la même façon :

```toml
[project]
preset = "laravel"
docroot = "public"
php = "8.4"
services = ["mysql:8.4", "redis"]
domain = "shop.test"

[[process]]
name = "queue"
cmd = "php artisan queue:work"

[[schedule]]
cron = "* * * * *"
cmd = "php artisan schedule:run"
```

Chaque clé est facultative. Une clé inconnue rend le fichier inutilisable, et l'erreur
indique sa ligne et sa clé ; le site lui-même fonctionne toujours. `[[process]]` et
`[[schedule]]` prennent les mêmes clés que dans un
[fichier de projet](processes-and-schedules.md).

## Ajouter un projet qui en a un

`okhre project add` lit le fichier. `preset`, `docroot`, `php` et `domain` complètent ce
que la ligne de commande ne donne pas (le domaine seulement si aucun autre site ne l'a),
une seule fois, quand le dossier est ajouté : leurs modifications ultérieures ne sont pas
lues. Une version de PHP ou un service de `services` qui manque ou qui est arrêté est
listé avec la commande qui l'installe ou l'active. Rien n'est installé ni activé de
soi-même.

Dans la fenêtre, le formulaire *Ajouter un site* indique qu'il a été rempli à partir du
fichier, liste ce que le fichier demande et qui manque, chacun avec *Installer* ou
*Activer*, et montre ses commandes avec un interrupteur, *Lancer ces commandes : je les
ai lues*.

## Approuver ses commandes

Un fichier partagé peut lancer des commandes sur votre PC : ses processus et tâches
planifiées ne tournent donc qu'une fois que vous les avez approuvés.
`okhre project approve <site>` les affiche, puis les laisse tourner. Dans la fenêtre, ils
attendent, grisés, sous *Vérifier*, qui les montre avec *Approuver*.

Les processus et tâches planifiées restent liés au fichier, qui est relu à chaque
`okhre reload` et à chaque modification du site. Quand le fichier change le `cmd`, le
`cwd` ou l'`env` d'un processus, ou le `cmd` d'une tâche planifiée, ces commandes
s'arrêtent et attendent à nouveau d'être approuvées ; une nouvelle ligne cron, ou un
nouveau `autostart`, `restart` ou nom, garde l'approbation. L'approbation est gardée sous
`approved` dans le fichier du projet : le SHA-256 de chaque commande approuvée.

Un processus propre au site qui porte le même nom remplace le processus partagé, et une
tâche planifiée identique à l'une de celles du site ne tourne qu'une fois. Les commandes
partagées se modifient dans le fichier, pas avec `okhre project process` ou `schedule`,
dont les listes montrent d'où vient chacune dans une colonne FROM. Sur la page Commandes,
elles portent la marque *Partagé* et n'ont pas de menu ….

## En écrire un

`okhre init <site>` écrit le `.okhre.toml` du site dans son dossier : son preset, sa racine
web, sa version de PHP, les services activés, son premier domaine, ses processus et ses
tâches planifiées. Il n'écrit jamais l'`env` d'un processus, qui peut contenir des secrets,
et indique quels processus en ont un. `--print` affiche le fichier sans l'écrire, et un
fichier existant n'est remplacé qu'avec `--force`. Les commandes qu'il écrit comptent comme
approuvées.

Dans la fenêtre, *Partager les réglages (.okhre.toml)* dans le menu … du site sur la page
Sites montre le fichier avant de l'écrire, et propose *Remplacer* quand il en existe déjà
un.
