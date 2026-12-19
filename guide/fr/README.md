# Guide d'Okhre Stack

*[English](../README.md)*

Okhre Stack fait tourner nginx, PHP, MySQL, Redis, Mailpit et RustFS pour vos projets PHP
sous Windows. Tout ce qu'il installe et écrit reste dans un seul dossier, le *dossier
racine* (`C:\Okhre`, sauf si vous en avez choisi un autre), et chaque service n'écoute que
sur 127.0.0.1.

Trois programmes travaillent ensemble :

- **L'agent** (`okhre-agent.exe`) démarre, surveille et arrête les services. Il en tourne
  un par utilisateur Windows, et il arrête tous les services avec lui quand il s'arrête.
- **La fenêtre** (`okhre-gui.exe`, *Okhre Stack* dans le menu Démarrer).
- **La commande `okhre`** (`okhre.exe`), qui fait tout ce que fait la fenêtre, et plus
  encore.

La fenêtre et la commande parlent toutes deux à l'agent, et l'une comme l'autre peut le
lancer.

## Lancer `okhre`

Les exemples de ce guide écrivent `okhre`. Lancez-les dans un terminal ouvert dans le
dossier racine :

```powershell
cd C:\Okhre
.\okhre status
```

Pour taper `okhre` depuis n'importe quel dossier, ajoutez le dossier racine à votre Path.

La commande `okhre` répond en anglais ; la fenêtre parle anglais et français.

## Sommaire

1. [Installer et mettre à jour Okhre Stack](install.md)
2. [Le dossier racine et ses réglages](root-folder.md)
3. [Les sites](sites.md)
4. [Domaines et HTTPS](domains-and-https.md)
5. [Versions de PHP et Xdebug](php.md)
6. [MySQL](mysql.md)
7. [Redis, Mailpit et RustFS](services.md)
8. [Installer, mettre à jour et revenir en arrière](versions.md)
9. [Processus et tâches planifiées](processes-and-schedules.md)
10. [Composer et les terminaux](composer-and-terminals.md)
11. [Partager les réglages d'un projet](sharing.md)
12. [La fenêtre](window.md)
13. [En cas de problème](troubleshooting.md)
14. [Retirer Okhre](removing.md)
15. [Référence des commandes](commands.md)
