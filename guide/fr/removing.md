# Retirer Okhre

## Installé avec le programme d'installation

Retirez *Okhre Stack* des *Applications installées* de Windows. Le programme de
désinstallation :

1. ferme la fenêtre ;
2. lance `okhre uninstall --yes`, qui retire ce qu'Okhre a mis en dehors de son dossier et
   arrête l'agent (voir plus bas) ;
3. supprime les programmes et les raccourcis.

Quand quelque chose n'a pas pu être retiré, par exemple parce que vous avez refusé une
demande de Windows, il demande s'il faut quand même supprimer les programmes. Si vous les
gardez, relancez plus tard le programme de désinstallation pour retirer le reste.

À la fin, une case, décochée, propose de supprimer aussi les réglages, les versions
installées et les bases de données du dossier racine. Laissez-la décochée pour les garder
en vue d'une installation ultérieure. Une désinstallation silencieuse
(`unins000.exe /VERYSILENT`) ne les supprime jamais.

## Depuis la fenêtre ou un terminal

```powershell
okhre uninstall
```

Réglages › Avancé › *Retirer Okhre de Windows* dans la fenêtre fait la même chose : il
montre la même liste et demande d'abord, et la fenêtre se ferme à la fin.

`okhre uninstall` retire ce qu'Okhre a mis en dehors de son dossier racine, dans cet
ordre :

1. son entrée dans votre Path (`okhre shim on`) ;
2. la valeur *Lancer avec Windows* ;
3. le bloc du fichier hosts (Windows demande les droits d'administrateur) ;
4. chaque autorité de certification créée par Okhre dans votre magasin de certificats
   (Windows vous demande de confirmer chacune) ;
5. les réglages de la fenêtre ;
6. puis il arrête l'agent et ses services.

Il ne liste que ce qui est présent et ne demande qu'une fois ; `--yes` passe cette
question, jamais celles de Windows. Ce que vous refusez reste, et il est nommé à la fin
avec la commande qui le retire ; le code de sortie vaut alors 1, et une nouvelle exécution
ne fait que ce qui reste.

Il laisse ce que ce dossier n'a pas écrit : une valeur *Lancer avec Windows* qui lance la
fenêtre d'un autre dossier, l'entrée d'une autre racine dans votre Path, et une autorité
qu'Okhre n'a pas créée. Il nomme les projets dont le dossier contient un `.okhre.toml` ;
ces fichiers appartiennent aux projets et restent en place.

Il ne supprime rien dans le dossier racine. Supprimez le dossier vous-même ensuite ; les
bases de données sont dans `<racine>\data`.
