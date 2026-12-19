# Le dossier racine et ses réglages

Tout ce qu'Okhre installe et écrit reste dans un seul dossier racine :

```
C:\Okhre\
  okhre*.exe              les programmes
  bin\nginx\1.30.8\       installé par `okhre nginx install`, ou un zip de nginx.org décompressé à la main
  bin\php\8.4.29\         installé par `okhre php install`, ou un zip de php.net (x64 NTS) décompressé à la main
  bin\shim\               php.exe et composer.exe, copiés là par l'agent à chaque démarrage
  etc\app.toml            les réglages d'Okhre
  etc\projects\shop.toml  un site, écrit par `okhre project add`
  etc\php\8.4\php.ini     les réglages de chaque version de PHP
  certs\ca\               l'autorité de certification locale d'Okhre, créée pour le premier site en HTTPS
  certs\sites\shop.crt    le certificat et la clé d'un site, signés par cette autorité
  data\                   les bases de données et les données des autres services
  logs\                   les journaux des services
```

L'agent crée le reste (`etc\nginx`, `run`, `temp`, `downloads`) à son premier démarrage.
Les fichiers temporaires des services restent dans `temp` : ceux de nginx, de MySQL
(`temp\mysql\8.4`) et de PHP, avec ses envois de fichiers et ses sessions
(`temp\php\8.4`).

Les programmes utilisent le dossier où ils se trouvent. `--root <dossier>`, ou la variable
d'environnement `OKHRE_ROOT`, en choisit un autre.

## etc\app.toml

À son premier démarrage, l'agent écrit un `etc\app.toml` commenté. Chaque réglage y est
facultatif :

```toml
[nginx]
slot = "1.30"             # par défaut : le nginx installé le plus récent. `okhre nginx use` le règle
http_port = 80            # 15080 si 80 est déjà pris
https_port = 443          # 15443 si 443 est déjà pris ; utilisé par les sites en HTTPS

[php."8.4"]               # seulement pour changer les valeurs par défaut ; `okhre php set` l'écrit
min = 1                   # processus php-cgi toujours lancés tant que 8.4 tourne
max = 8                   # 9 au plus ; d'autres démarrent quand tous sont occupés
idle = 300                # secondes avant l'arrêt d'un processus en trop
max_requests = 0          # requêtes avant le remplacement d'un processus ; 0 : jamais
hold = false              # true : `okhre php update` ne touche pas à 8.4
run = false               # true : tourne même si aucun site activé ne l'utilise

[php]
default = "8.4"           # le PHP de `php` hors des projets. Par défaut : le plus récent installé

[composer]
default = "2"             # la branche de Composer que lance `composer`. Par défaut : 2, sinon 2.2
```

MySQL, Redis, Mailpit et RustFS ont leurs propres sections ; voir [MySQL](mysql.md) et
[Redis, Mailpit et RustFS](services.md). `okhre reload` applique une modification sans tout
redémarrer. Quand le fichier contient une erreur, l'agent ne démarre pas, et
`okhre agent start` comme la fenêtre indiquent le fichier, la ligne et la clé.

## En dehors du dossier racine

Okhre n'écrit que ceci, et chaque fois seulement quand vous le demandez :

- les réglages propres à la fenêtre, dans `%APPDATA%\Okhre Stack\gui.toml` ;
- le bloc `# BEGIN okhre` du fichier hosts, avec vos droits d'administrateur
  ([Domaines et HTTPS](domains-and-https.md)) ;
- son autorité de certification locale dans les certificats de confiance de votre
  utilisateur Windows ;
- une entrée dans votre Path tant que `okhre shim on` est actif
  ([Composer et les terminaux](composer-and-terminals.md)) ;
- la valeur *Lancer avec Windows*, tant qu'elle est activée ([La fenêtre](window.md)) ;
- le `.okhre.toml` d'un projet, avec `okhre init` ou *Partager les réglages*
  ([Partager les réglages d'un projet](sharing.md)) ;
- avec le programme d'installation : le raccourci du menu Démarrer, celui du bureau s'il
  est coché, et l'entrée dans les *Applications installées*.

Okhre ne modifie jamais aucun autre fichier du dossier d'un projet, comme son `.env`.
[`okhre uninstall`](removing.md) retire tout cela.
