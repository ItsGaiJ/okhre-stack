# En cas de problème

## okhre doctor

```powershell
okhre doctor
```

Il vérifie ce qui pose le plus souvent problème sur un PC, une ligne par vérification, et
ne change rien :

- chaque PHP installé démarre (il a besoin du runtime Visual C++) ;
- quel autre programme occupe le port 80, le port 443 ou l'un des ports d'Okhre ;
- le fichier hosts ;
- l'autorité de certification d'Okhre : si Windows lui fait confiance, et combien de jours
  il lui reste ;
- les plages de ports que Windows garde pour son propre usage ;
- l'espace libre sur le lecteur du dossier racine ;
- le shim dans votre Path ;
- comment exclure le dossier racine de Microsoft Defender, que la commande ne peut pas lire
  sans droits d'administrateur.

Chaque ligne est `ok`, `info`, `warning` ou `problem`, et le code de sortie vaut 1 quand
l'une d'elles est un problème.

## Un service ne tourne pas

`okhre status` liste chaque service avec son état (`running, busy` pour un processus PHP
qui traite une requête), son identifiant de processus, son port, ses redémarrages et sa
durée de fonctionnement. Viennent ensuite les requêtes qui attendent un processus PHP, et
ce qui empêche un service de tourner ou d'avoir son port.

- Un service qui s'arrête de lui-même est relancé, avec une pause qui s'allonge entre les
  essais.
- Un service n'est considéré comme en marche que tant que le processus lancé par Okhre est
  bien celui qui écoute sur son port.
- Quand le port d'un processus PHP est occupé, Okhre en prend un autre.
- Quand un autre programme occupe le port d'un service, `okhre status` et la fenêtre le
  nomment. Pour nginx sur les ports 80 et 443, voir
  [Domaines et HTTPS](domains-and-https.md#les-ports-80-et-443).
- `okhre logs <service>` affiche les dernières lignes de son journal, chacune avec sa date
  et son heure ; `-f` continue de le suivre. Le journal de nginx comprend les lignes de son
  `error.log` et de son `access.log`. La page Journaux de la fenêtre fait de même, et les
  fichiers sont dans `logs\`.

![La page Journaux qui suit nginx](images/logs.png)

## L'agent ne démarre pas

`okhre agent start` et le bouton *Lancer l'agent* de la fenêtre disent pourquoi. Pour une
erreur dans `etc\app.toml`, ils indiquent le fichier, la ligne et la clé ; une erreur dans
un fichier de projet ne rend invalide que ce site, et `okhre project list` dit pourquoi.
L'agent refuse aussi un dossier racine dont il ne peut pas lire le chemin ; voir
[Le chemin du dossier](install.md#le-chemin-du-dossier).

Quand un agent d'une autre version d'Okhre tourne, `okhre agent stop` l'arrête, et la
fenêtre propose *Redémarrer l'agent*.

## À savoir aussi

- *Windows a protégé votre ordinateur* à l'ouverture du programme d'installation ou d'un
  programme du zip : voir [Si Windows vous avertit](install.md#si-windows-vous-avertit).
- Quand l'agent s'arrête, chaque service qu'il a lancé s'arrête avec lui.
- `php` dans un terminal lance un autre PHP : un `php` du Path de la machine passe en
  premier. Voir
  [Avec un autre PHP sur votre PC](composer-and-terminals.md#avec-un-autre-php-sur-votre-pc).
- `curl` échoue sur un site Okhre en HTTPS : utilisez `curl --ssl-no-revoke` ; voir
  [HTTPS](domains-and-https.md#https).
- PHP ne démarre pas : installez le
  [Redistribuable Visual C++ (x64)](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist).

## Codes de sortie

| Code | Signification |
| --- | --- |
| 0 | Réussite. |
| 1 | Une erreur signalée par l'agent, ou une vérification ou une étape qui a échoué. |
| 2 | L'agent n'est pas en marche, ou son canal appartient à un autre utilisateur Windows. |
| 3 | Une erreur dans la ligne de commande. |
