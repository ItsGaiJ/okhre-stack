# Redis, Mailpit et RustFS

```powershell
okhre redis install        # sans version : la plus récente
okhre mailpit install
okhre rustfs install
okhre service on redis     # le lancer maintenant et avec l'agent ; off l'arrête pour de bon
okhre redis env            # hôte, port, mot de passe et URL (aussi mailpit, rustfs)
```

Chacun vient des versions GitHub de son projet (`redis-windows/redis-windows`,
`axllent/mailpit`, `rustfs/rustfs`) et il est vérifié avec le SHA-256 que GitHub publie
pour le fichier. Une version qui n'en a pas n'est pas proposée.

## Redis

Okhre utilise le build Cygwin de Redis. Chaque `majeure.mineure` a son propre
emplacement, avec son port (15379 pour le premier) et son dossier de données,
`data\redis\8.12\`.

`etc\redis\8.12\redis.conf` est écrit une seule fois et vous appartient. redis-server
tourne avec `00-okhre.conf`, réécrit à chaque démarrage avec le port, `bind 127.0.0.1` et
le dossier de données, qui inclut d'abord `redis.conf` : ces clés-là l'emportent donc. Les
chemins de ces deux fichiers sont des chemins Cygwin : `/cygdrive/d/dossier` pour
`D:\dossier`.

Laravel a besoin de `REDIS_CLIENT=predis`, sauf si PHP a l'extension `redis`.

## Mailpit

Mailpit attrape chaque courriel envoyé au port SMTP 11025, si bien qu'aucun ne quitte
votre PC. Lisez-les dans son interface web, à `http://127.0.0.1:18025`. Les courriels sont
gardés dans `data\mailpit\mailpit.db`.

## RustFS

RustFS répond aux appels S3 sur le port 15090, avec sa console à
`http://127.0.0.1:15091/rustfs/console/`. Les fichiers sont gardés dans `data\rustfs\`. La
clé et le secret sont `rustfsadmin` / `rustfsadmin`. `okhre rustfs env` donne le point de
terminaison, les clés et la région, avec l'adressage en style chemin activé. Il ne crée
aucun bucket : créez-en un dans la console.

## Les faire tourner

Un seul Mailpit et un seul RustFS tournent à la fois : la version installée la plus
récente, ou `slot` dans `[mailpit]` ou `[rustfs]` de `etc\app.toml`, où leurs ports
peuvent aussi être changés.

`okhre service on <nom>` lance un service maintenant et à chaque démarrage de l'agent, en
réglant `run` dans `etc\app.toml` ; `off` l'arrête et le garde arrêté. Cela fonctionne
pour `mysql-8.4`, `redis-8.12`, `mailpit`, `rustfs` et `php84` (une version de PHP gardée
lancée sans site) ; `mysql` ou `redis` seul suffit quand une seule version est installée.

Sur la page Services de la fenêtre, chacun d'eux a son interrupteur, ses ports et un
menu … :

- *Infos de connexion* affiche ce qu'imprime `okhre <outil> env`, chaque valeur avec son
  propre bouton *Copier*.
- *Ouvrir l'interface web* pour Mailpit, et *Ouvrir la console* pour RustFS.
- *Bases de données* pour MySQL ; voir [MySQL](mysql.md#bases-de-données).

![La page Services](images/services.png)

Retirer Redis, Mailpit ou RustFS garde ses données, sauf si vous choisissez de les
supprimer et tapez son nom.
