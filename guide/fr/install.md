# Installer et mettre à jour Okhre Stack

## Configuration requise

- Windows 10 ou 11, 64 bits. Les programmes d'Okhre n'ont besoin de rien d'autre.
- Le Redistribuable Visual C++ (x64), dont PHP a besoin. S'il manque, `okhre doctor`,
  le message d'erreur et le bouton *Ouvrir la page de téléchargement* de la fenêtre
  mènent à la [page de Microsoft](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist).

## Avec le programme d'installation

Téléchargez `okhre-stack-<version>-setup.exe` sur la
[page des versions](https://github.com/ItsGaiJ/okhre-stack/releases) et lancez-le. Il parle
anglais et français.

- Il installe Okhre pour votre utilisateur Windows uniquement.
- Il propose `C:\Okhre`. Un autre dossier doit être vide ou contenir un Okhre précédent, et
  son chemin ne peut contenir que des lettres de A à Z, des chiffres, des espaces et de la
  ponctuation (voir [Le chemin du dossier](#le-chemin-du-dossier)).
- Seuls vous, les administrateurs et Windows pouvez modifier un dossier qu'il crée.
- Il ajoute *Okhre Stack* au menu Démarrer, et au bureau si vous cochez la case.
- Il ajoute Okhre aux *Applications installées* de Windows, d'où vous pouvez le retirer
  (voir [Retirer Okhre](removing.md)).

Pour installer sans aucune fenêtre, par exemple depuis un script :

```powershell
.\okhre-stack-<version>-setup.exe /VERYSILENT /DIR="D:\Okhre"
```

## Avec le zip

`okhre-stack-<version>-x64.zip` contient un dossier, `Okhre`, avec les cinq programmes, les
licences et un court `README.txt`. Décompressez-le où vous voulez et ouvrez
`okhre-gui.exe`.

Sur un PC où d'autres comptes Windows existent, tous les comptes peuvent modifier un
dossier créé à la racine d'un lecteur, comme `C:\Okhre`. Pour le réserver à vous, aux
administrateurs et à Windows, comme le fait le programme d'installation, lancez ceci dans
ce dossier :

```powershell
.\okhre protect-folder .
```

## Vérifier le téléchargement

La page de la version contient aussi `SHA256SUMS.txt`, avec une ligne par fichier. Pour
vérifier un fichier :

```powershell
Get-FileHash .\okhre-stack-<version>-setup.exe
```

L'empreinte affichée doit correspondre à la ligne de ce fichier dans `SHA256SUMS.txt`
(majuscules ou minuscules, peu importe).

Chaque fichier a aussi une attestation de build, qui atteste qu'il a été produit par le
workflow de publication de ce dépôt, à partir du commit étiqueté. Avec
[GitHub CLI](https://cli.github.com) :

```powershell
gh attestation verify .\okhre-stack-<version>-setup.exe --repo ItsGaiJ/okhre-stack
```

## Si Windows vous avertit

Windows marque les fichiers téléchargés depuis Internet. Microsoft Defender SmartScreen
peut alors arrêter un programme marqué qu'il ne connaît pas encore, comme une nouvelle
version, avec *Windows a protégé votre ordinateur*. Une fois le téléchargement vérifié :

- **Le programme d'installation :** cliquez sur *Informations complémentaires*, puis sur
  *Exécuter quand même*. Si *Exécuter quand même* n'apparaît pas, faites un clic droit sur
  le fichier, choisissez *Propriétés*, cochez *Débloquer*, cliquez sur *OK* et relancez-le.
- **Le zip :** débloquez le zip de la même façon *avant* de le décompresser, pour que les
  programmes qu'il contient ne soient pas marqués eux non plus. Si vous l'avez déjà
  décompressé, lancez ceci dans le dossier `Okhre` :

  ```powershell
  Get-ChildItem -Recurse | Unblock-File
  ```

Débloquer ne modifie que les fichiers que vous choisissez, et seulement cette marque.

**Contrôle intelligent des applications.** Sur certains PC sous Windows 11, le Contrôle
intelligent des applications (Smart App Control) est activé : il bloque les programmes qui
ne sont pas signés et ne propose pas *Exécuter quand même*. Les programmes d'Okhre ne sont
pas encore signés : ils ne peuvent donc pas fonctionner sur un tel PC, et les débloquer n'y
change rien.

## Le chemin du dossier

MySQL, PHP et nginx ne savent pas lire un chemin qui contient autre chose que des lettres
de A à Z, des chiffres, des espaces et de la ponctuation, comme une lettre accentuée. Le
programme d'installation refuse un tel dossier, et l'agent ne démarre pas dedans
(`root_path_not_ascii`) ; `okhre agent start` le vérifie d'abord. Choisissez un dossier
comme `C:\Okhre`.

## Mettre à jour Okhre

Réglages › À propos › *Rechercher des mises à jour*, ou `okhre update`, demande à GitHub la
version la plus récente et la compare à la vôtre. Quand une version plus récente est
sortie, *Nouveautés* ouvre sa page, où se trouvent le programme d'installation et le zip.
Okhre ne pose la question que lorsque vous cliquez ou lancez la commande, et ne télécharge
ni n'installe rien de lui-même.

Lancez le nouveau programme d'installation. Il trouve l'installation précédente, ferme la
fenêtre, arrête l'agent et ses services, remplace les programmes, puis relance ce qui
tournait. Vos réglages, versions installées, bases de données, certificats et journaux
restent tels quels.

Avec le zip : quittez la fenêtre (*Quitter* dans le menu de l'icône de la zone de
notification), arrêtez l'agent (`okhre agent stop`), remplacez les cinq programmes, puis
rouvrez la fenêtre.

## Les programmes

| Programme | Rôle |
| --- | --- |
| `okhre-gui.exe` | La fenêtre, et l'icône dans la zone de notification. |
| `okhre.exe` | La ligne de commande. |
| `okhre-agent.exe` | L'agent, qui fait tourner les services. |
| `okhre-helper.exe` | Écrit les domaines d'Okhre dans le fichier hosts. Il tourne avec les droits d'administrateur, et seulement quand vous le demandez (`okhre hosts sync`, *Mettre à jour hosts*). |
| `okhre-shim.exe` | Copié sous les noms `php.exe` et `composer.exe` dans `bin\shim`, pour les [terminaux](composer-and-terminals.md). |

Suite : [ajouter votre premier site](sites.md).
