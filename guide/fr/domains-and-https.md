# Domaines et HTTPS

## Les domaines

Les domaines d'un site, comme `shop.test`, mènent au site une fois qu'ils sont dans le
fichier hosts. L'agent ne touche jamais à ce fichier. C'est `okhre hosts sync`, ou *Mettre
à jour hosts* dans la fenêtre, qui lance `okhre-helper.exe`, et Windows demande les droits
d'administrateur. Le helper vérifie chaque domaine, ne réécrit que le bloc
`# BEGIN okhre` … `# END okhre`, garde le fichier précédent sous `run\hosts.backup` et
vide le cache DNS de Windows.

D'ici là, `okhre project add` et `okhre project list` indiquent les domaines manquants, la
fenêtre propose *Mettre à jour hosts* sur la page Sites, et l'adresse
`http://localhost:<port>` du site fonctionne sans eux. `okhre hosts status` liste les
domaines manquants et les entrées restées en trop.

## HTTPS

Un site avec `tls = true` et un domaine est aussi servi sur `https://<domaine>`. Pour le
premier site de ce genre, l'agent crée une autorité de certification (CA) locale dans
`certs\ca\` : ECDSA P-256, valable 10 ans, au nom de votre utilisateur Windows et de votre
ordinateur. Il signe ensuite pour le site un certificat valable 397 jours, pour ses
domaines, `*.<domaine>` pour chacun, `localhost` et `127.0.0.1`. Le certificat est émis à
nouveau quand les domaines changent, et 30 jours avant son expiration.

`okhre tls trust`, ou *Approuver* dans la fenêtre, ajoute l'autorité aux certificats de
confiance de votre utilisateur Windows ; Windows vous demande de confirmer. Edge et Chrome
font alors confiance aux sites, tout comme Firefox 120 ou plus récent une fois redémarré.
Dans les versions plus anciennes de Firefox, mettez `security.enterprise_roots.enabled` à
`true` dans `about:config`.

Un site en HTTPS ne répond sur ses domaines qu'en HTTPS : leur adresse `http://` y
redirige.

Le `curl.exe` de Windows vérifie si un certificat a été révoqué, ce à quoi une autorité
locale ne peut pas répondre. Utilisez `curl --ssl-no-revoke`.

### Gardez la clé de l'autorité pour vous

`certs\ca\ca.key` peut signer un certificat pour n'importe quel site web, et vos
navigateurs lui feraient confiance. Ne la partagez pas et ne la copiez pas sur un autre
ordinateur.

### Utiliser l'autorité de mkcert

Si vous utilisez déjà [mkcert](https://github.com/FiloSottile/mkcert),
`okhre tls import-mkcert` copie son autorité depuis le `CAROOT` de mkcert et l'utilise à
la place de celle d'Okhre. Ajoutez `--replace` quand l'autorité d'Okhre a déjà signé des
certificats ; ils sont alors émis à nouveau.

## Les ports 80 et 443

nginx écoute sur les ports 80 et 443. Quand un autre programme occupe l'un d'eux, nginx
utilise 15080 ou 15443 à la place, les adresses des sites portent alors ce port
(`https://shop.test:15443`), et `okhre status` nomme ce programme. Okhre réessaie 80 et
443 à chaque démarrage de nginx. D'autres ports peuvent être réglés dans
[`etc\app.toml`](root-folder.md#etcapptoml).

## Les retirer

`okhre hosts clear` retire le bloc d'Okhre du fichier hosts, et `okhre tls untrust` retire
de vos certificats de confiance toutes les autorités créées par Okhre (cela fonctionne sans
l'agent). `okhre uninstall` retire tout cela et le reste ; voir [Retirer Okhre](removing.md).
