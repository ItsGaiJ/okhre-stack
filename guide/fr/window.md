# La fenêtre

Ouvrez *Okhre Stack* depuis le menu Démarrer, ou lancez `okhre gui`. La fenêtre se
connecte à l'agent en marche, ou propose de le lancer. Chaque utilisateur Windows a une
seule fenêtre : la rouvrir ramène au premier plan celle qui est déjà ouverte.

## Les pages

![La page Vue d'ensemble](images/overview.png)

| Page | Ce qu'elle contient |
| --- | --- |
| Vue d'ensemble | Ce qui tourne, les sites qui répondent, et ce qui demande votre attention. |
| Sites | Ajouter, modifier, activer et désactiver, ouvrir et supprimer des [sites](sites.md). |
| Commandes | Les [processus et tâches planifiées](processes-and-schedules.md) de chaque site, et un [terminal](composer-and-terminals.md#un-terminal-pour-un-site) dans son dossier. |
| Services | Activer, désactiver et redémarrer les services, en liste ou en cartes, avec un panneau de journal. Les infos de connexion, les [bases de données](mysql.md#bases-de-données) de MySQL, et les pages web de Mailpit et de RustFS. |
| Journaux | Suit nginx, les processus d'une version de PHP, ou les processus et tâches planifiées d'un site, chaque ligne avec sa date, son heure et le processus qui l'a écrite. |
| Versions | Installer, mettre à jour, revenir en arrière et supprimer des [versions](versions.md) de PHP, Composer, nginx, MySQL, Redis, Mailpit et RustFS. |
| Réglages | L'apparence de la fenêtre, les terminaux, *Lancer avec Windows* et les options avancées. |

Un avis en haut d'une page montre ce qui concerne cette page, le plus important d'abord :
sur Sites, le fichier hosts pas à jour (*Mettre à jour hosts*) ou l'autorité de
certification d'Okhre pas approuvée (*Approuver*) ; sur Services, un service bloqué, ou un
réglage qui demande un redémarrage (*Redémarrer*) ; sur Versions, une mise à jour qui est
revenue en arrière. Un service qui ne peut pas démarrer parce qu'un autre programme occupe
son port nomme ce programme. Une version de PHP indique combien de ses processus sont
occupés et combien de requêtes attendent.

Le **?** à droite du titre de chaque page dit en une phrase à quoi sert la page, et *En
savoir plus dans le guide* ouvre dans votre navigateur la partie de ce guide qui en parle.

Au premier démarrage, une fois le style choisi, une courte visite montre chaque page à
tour de rôle avec la même phrase, et se termine en indiquant par où commencer ; quand
l'agent n'est pas en marche, cette dernière carte propose d'abord *Lancer l'agent*. Entrée
ou → avance, ← revient en arrière, et *Passer la visite* ou Échap la termine.
Réglages › *Revoir la visite* la montre une nouvelle fois.

## Les styles

Le premier démarrage demande la langue, déjà réglée sur le français quand Windows est en
français et sur l'anglais sinon (aussi dans Réglages › Général), et un style, avec une
carte par style et un petit aperçu :

- **Okhre**, des cartes douces (par défaut) ;
- **Flat**, des lignes posées directement sur la fenêtre, sans ombres ;
- **Crisp**, de petits coins et des bords fins ;
- **Glass**, des panneaux translucides sur des lueurs chaudes.

Un clic l'applique à toute la fenêtre, et *Continuer* le garde. Réglages › Apparence le
change plus tard, avec le *Thème* (clair, sombre ou celui du système), la *Densité*
(*Aérée* donne plus de place aux lignes, aux boutons et aux espaces que *Compacte* ; le
texte garde sa taille) et la *Navigation* (barre latérale ou barre du haut). Un style ne
change que l'apparence de la fenêtre, jamais l'emplacement des choses. La fenêtre est en
anglais et en français.

## L'icône de la zone de notification

Fermer la fenêtre la cache dans la zone de notification ; un clic sur l'icône, ou
`okhre gui`, la montre à nouveau. *Quitter* dans le menu de l'icône ferme la fenêtre et
l'icône, et laisse tourner l'agent et ses services.

Réglages › *Lancer avec Windows* (désactivé par défaut) lance l'icône à l'ouverture de
session, avec l'agent et sans la fenêtre. Il écrit la valeur « Okhre Stack » de
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, et le désactiver supprime la valeur.

`okhre-gui.exe --tray` démarre avec l'icône seule, et lance l'agent s'il ne tourne pas.
`okhre-gui.exe --quit` ferme la fenêtre ouverte, comme le fait *Quitter*.

## Les réglages

![La page Réglages](images/settings.png)

- *Utiliser le PHP d'Okhre dans les terminaux* et *PHP hors des sites* : voir
  [Composer et les terminaux](composer-and-terminals.md).
- Avancé › *Installer depuis un fichier* : ajoute *Installer depuis un fichier* à côté de
  *Retour* dans la liste des versions proposées, avec une boîte de dialogue qui s'ouvre
  dans Téléchargements. Quand les serveurs de MySQL refusent un téléchargement, l'avis le
  propose avec *Ouvrir la page de téléchargement*, quel que soit le réglage.
- Avancé › *Afficher les actions de maintenance* : ajoute *Réexaminer le dossier bin* à la
  page Versions (`okhre rescan`), ainsi que *Retirer les domaines d'Okhre*
  (`okhre hosts clear`) et *Ne plus faire confiance* (`okhre tls untrust`) aux Réglages.
  Chacun demande d'abord.
- Avancé › *Retirer Okhre de Windows* : voir [Retirer Okhre](removing.md).
- À propos : la version d'Okhre (et celle de l'agent, quand un agent plus ancien ou plus
  récent tourne encore), *Rechercher des mises à jour* (voir
  [Mettre à jour Okhre](install.md#mettre-à-jour-okhre)), et *Guide*, qui ouvre le sommaire
  de ce guide.

La fenêtre garde ses propres réglages (langue, style, thème, densité, navigation, liste ou
cartes, options avancées) pour chaque utilisateur Windows dans
`%APPDATA%\Okhre Stack\gui.toml`. Réglages › *Réinitialiser les réglages de la fenêtre*,
ou `okhre gui reset`, supprime ce fichier et remet les valeurs par défaut : la fenêtre
redemande alors un style.

## L'agent

Quand l'agent n'est pas en marche, la fenêtre propose *Lancer l'agent*. Quand il ne peut
pas démarrer, la fenêtre dit pourquoi ; pour une erreur dans `etc\app.toml`, avec le
fichier, la ligne et la clé. Quand un agent d'une autre version d'Okhre tourne, la fenêtre
le signale et propose *Redémarrer l'agent*, qui l'arrête et lance le sien.
