# Installer, mettre à jour et revenir en arrière

Chaque outil qu'Okhre fait tourner a les mêmes commandes, et une section sur la page
Versions de la fenêtre :

```powershell
okhre php available        # ce qui peut être installé
okhre php install 8.4
okhre php list             # ce qui est installé
okhre php update 8.4       # le dernier correctif, avec retour en arrière s'il ne démarre pas
okhre php rollback 8.4
okhre php remove 8.4
```

`nginx`, `mysql`, `composer`, `redis`, `mailpit` et `rustfs` prennent les mêmes verbes à
la place de `php`.

![La page Versions](images/versions.png)

## D'où viennent les fichiers

| Outil | Source | Vérifié avec |
| --- | --- | --- |
| PHP | php.net | le SHA-256 que php.net publie |
| Xdebug | php.net | rien n'est publié : Okhre demande d'abord ([PHP](php.md#xdebug)) |
| nginx | les versions GitHub de nginx | le SHA-256 que GitHub publie |
| MySQL | `cdn.mysql.com` | la signature GPG de MySQL ([MySQL](mysql.md)) |
| Composer | `getcomposer.org` | son SHA-256 et sa signature par la clé de Composer ([Composer](composer-and-terminals.md)) |
| Redis, Mailpit, RustFS | leurs versions GitHub | le SHA-256 que GitHub publie |

Chaque téléchargement passe par HTTPS et il est vérifié avant d'être décompressé ; un
fichier qui échoue est supprimé et rien n'est installé. php.net ne publie pas de somme de
contrôle pour les anciens correctifs de PHP ni pour Xdebug : ceux-là demandent
`--unverified`, et la fenêtre demande d'abord. Une version de Redis, Mailpit ou RustFS sans
somme de contrôle n'est pas proposée.

Okhre ne cherche de nouvelles versions que lorsque vous le demandez :
`okhre <outil> available`, ou *Rechercher de nouvelles versions* dans la fenêtre.

## Mises à jour et retours en arrière

`update` installe le dernier correctif d'une version et passe dessus. Quand le nouveau
build ne démarre pas, Okhre revient de lui-même en arrière et le signale. `rollback`
revient au correctif qui était actif avant la dernière mise à jour ; PHP le garde 7 jours.
`install` sur une version déjà présente place son dernier correctif à côté du correctif
actif, sans passer dessus ; c'est ensuite `update` qui fait le changement.
`hold = true` sous une version de PHP dans [`etc\app.toml`](root-folder.md#etcapptoml) fait
que `okhre php update` n'y touche pas.

MySQL copie aussi ses données avant chaque mise à jour ; voir
[MySQL](mysql.md#mises-à-jour-et-retour-en-arrière).

`remove` désinstalle une version ; une version de PHP seulement quand plus aucun site
activé ne l'utilise, et un dossier que vous avez placé à la main reste sur le disque.
Retirer MySQL, Redis, Mailpit ou RustFS garde ses données, sauf si vous demandez de les
supprimer.

## nginx

Un seul nginx sert tous les sites. Ses emplacements sont les branches de nginx : 1.30 est
la stable (paire), 1.31 la mainline (impaire). `okhre nginx install` sans version prend la
stable la plus récente, et les branches plus anciennes affichent un avertissement.
`okhre nginx use 1.31`, ou *Utiliser cette version* dans la fenêtre, règle
`[nginx] slot` dans `etc\app.toml` et redémarre nginx avec cette version ;
`okhre nginx list` marque celle qui est utilisée. Retirer cette version efface le réglage.

## Les fichiers que vous avez téléchargés vous-même

`install --file` installe un fichier téléchargé à la main, vérifié comme un
téléchargement :

```powershell
okhre php install --file php-8.4.29-nts-Win32-vs17-x64.zip
okhre mysql install --file mysql-8.4.11-winx64.zip
okhre composer install --file composer.phar
```

Un zip de PHP doit garder le nom que php.net lui donne, et il reste là où il est. Dans la
fenêtre, Réglages › Avancé › *Installer depuis un fichier* ajoute *Installer depuis un
fichier* à la liste des versions proposées.

Un build copié à la main dans `bin\php\`, `bin\nginx\` ou le dossier `bin` d'un autre
outil est utilisé tel quel : `okhre rescan`, ou *Réexaminer le dossier bin* avec
Réglages › Avancé › *Afficher les actions de maintenance*, l'enregistre.
