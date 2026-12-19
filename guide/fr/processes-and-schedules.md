# Processus et tâches planifiées

## Les processus

Un site peut faire tourner ses propres processus, comme un worker de file d'attente ou
`npm run dev`. Chacun est un service nommé `<site>/<nom>`, enregistré dans le
[fichier du projet](sites.md#le-fichier-du-projet) :

```toml
[[process]]
name = "queue"
cmd = "php artisan queue:work"
autostart = true           # démarre et s'arrête avec le site
restart = "on-failure"     # ou "always", "never"
cwd = "frontend"           # facultatif, un dossier dans le projet
env = { QUEUE = "high" }   # facultatif
```

Ou depuis un terminal :

```powershell
okhre project process add shop queue --cmd "php artisan queue:work" --autostart
```

`cmd` passe par `cmd.exe`, sans fenêtre, dans le dossier du projet (ou `cwd`), avec la
version de PHP du site en tête du Path. Il est considéré comme lancé au bout de
2 secondes.

- `on-failure` le relance après une pause quand il s'arrête avec une erreur, et le laisse
  arrêté quand il se termine avec 0.
- `always` le relance après tout arrêt.
- `never` le laisse arrêté.

Son code de sortie s'affiche dans `okhre status`, et son journal est
`logs\projects\<site>\<nom>.log`.

Arrêter un processus arrête tout ce qu'il a lancé, comme `npm run dev` avec son node et
son esbuild. Windows n'a pas de moyen doux d'arrêter un programme : un worker arrêté au
milieu d'une tâche perd donc cette tentative. Désactiver ou retirer le site arrête ses
processus, et l'activer lance ceux qui ont `autostart`.

## Les tâches planifiées

Un site peut aussi lancer des commandes à heures fixes, comme cron. Pour Laravel, une
ligne lance son planificateur chaque minute :

```toml
[[schedule]]
cron = "* * * * *"
cmd  = "php artisan schedule:run"
```

Ou : `okhre project schedule add shop "* * * * *" --cmd "php artisan schedule:run"`.

`cron` a cinq champs, à l'heure locale de cet ordinateur : minute, heure, jour du mois,
mois et jour de la semaine (0 ou 7 est dimanche). Chacun est un nombre, un intervalle
(`1-5`), un pas (`*/10`, `0-30/5`), une liste (`1,15`) ou `*` ; les noms (`mon`) et
`@daily` ne sont pas lus. Quand les deux champs de jour sont renseignés, il suffit que
l'un des deux corresponde, comme dans cron.

L'agent vérifie les lignes de chaque site activé au début de chaque minute, et lance
celles qui sont dues comme un processus qui n'est pas relancé : par `cmd.exe` dans le
dossier du projet, avec la version de PHP du site en tête du Path.

- Une exécution encore en cours quand sa ligne revient à échéance est sautée, avec une
  ligne `schedule_skipped` dans le journal.
- Les exécutions manquées pendant que l'agent était arrêté ou que l'ordinateur était en
  veille ne sont pas rattrapées.
- Quand on recule l'heure d'une heure, une ligne due pendant l'heure répétée s'exécute
  une fois. Quand on l'avance, une ligne due pendant l'heure sautée ne s'exécute pas ce
  jour-là.

Chaque exécution écrit une ligne de début, sa sortie, puis son code de sortie et sa durée
dans `logs\projects\<site>\schedule.log`, que `okhre logs <site>/schedule` suit ; un
processus ne peut donc pas s'appeler `schedule`. Les commandes qu'une exécution laisse
tourner en arrière-plan continuent jusqu'à ce qu'elles se terminent. La dernière exécution
de chaque ligne s'affiche dans `okhre project schedule list` et dans la fenêtre, jusqu'au
redémarrage de l'agent. `okhre project schedule run shop 1` lance la ligne 1 maintenant,
qu'elle soit due ou non.

## Dans la fenêtre

![La page Commandes](images/commands.png)

La page Commandes liste les processus de chaque site avec leur état (et leur code de
sortie), *Redémarrer*, leur journal et un interrupteur ; leur menu … propose *Modifier* et
*Supprimer*. Un site se replie sur une ligne qui indique combien de ses processus
tournent. Dans une fenêtre étroite, la page défile sur le côté (Maj + molette, ou la barre
du bas).

*Ajouter un processus*, en haut de la page, à côté d'un site ou dans le menu … du site sur
la page Sites, demande le nom, la commande, le dossier, quand le relancer et s'il démarre
avec le site.

Les tâches planifiées d'un site sont listées sous ses processus : ce que signifie la ligne
(*Chaque minute*, *Tous les jours à 02:30*, *Personnalisé*), la dernière exécution (son
point en rouge quand elle a échoué), la ligne et la commande, *Lancer*, le
journal, et un menu … avec *Modifier* et *Supprimer*. *Ajouter une tâche planifiée*
demande quand (chaque minute, toutes les heures à une minute donnée, tous les jours à une
heure donnée, chaque semaine un jour donné à une heure donnée, ou une ligne cron
personnalisée) et la commande.

La page Sites indique combien de processus d'un site tournent et combien il a de tâches
planifiées. La vue d'ensemble les compte, et celui qui échoue s'affiche sous *À
surveiller*. Les processus ne sont pas des services : la page Services ne les liste donc
pas ; la page Journaux les suit ensemble ou un par un, et le journal des tâches planifiées
sous *Tâches planifiées*.

Les processus et tâches planifiées venus du `.okhre.toml` d'un projet ne tournent qu'une
fois que vous les avez approuvés ; voir
[Partager les réglages d'un projet](sharing.md).
