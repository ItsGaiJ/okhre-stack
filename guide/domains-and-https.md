# Domains and HTTPS

## Domains

A site's domains, such as `shop.test`, reach it once they are in the hosts file. The agent
never touches that file. Instead, `okhre hosts sync`, or *Update hosts* in the window,
starts `okhre-helper.exe`, and Windows asks for admin rights. The helper checks every
domain, rewrites only the `# BEGIN okhre` … `# END okhre` block, keeps the previous file
as `run\hosts.backup`, and clears Windows' DNS cache.

Until then, `okhre project add` and `okhre project list` say which domains are missing,
the window offers *Update hosts* on the Sites page, and the site's
`http://localhost:<port>` address works without them. `okhre hosts status` lists the
missing domains and the entries left over.

## HTTPS

A site with `tls = true` and a domain is also served on `https://<domain>`. For the first
such site, the agent creates a local certificate authority (CA) in `certs\ca\`: ECDSA
P-256, valid 10 years, named after your Windows user and computer. It then signs a
certificate for the site, valid 397 days, for its domains, `*.<domain>` for each,
`localhost` and `127.0.0.1`. The certificate is issued again when the domains change, and
30 days before it expires.

`okhre tls trust`, or *Trust* in the window, adds the CA to your Windows user's trusted
certificates; Windows asks you to confirm. Edge and Chrome then trust the sites, and so
does Firefox 120 or later once restarted. In older Firefox versions, set
`security.enterprise_roots.enabled` to `true` in `about:config`.

A site with HTTPS answers on its domains over HTTPS only: their `http://` address
redirects there.

Windows' own `curl.exe` checks whether a certificate was revoked, which a local CA cannot
answer. Use `curl --ssl-no-revoke`.

### Keep the CA's key to yourself

`certs\ca\ca.key` can sign a certificate for any website, and your browsers would trust
it. Do not share it or copy it to another computer.

### Using mkcert's CA

If you already use [mkcert](https://github.com/FiloSottile/mkcert),
`okhre tls import-mkcert` copies its CA from mkcert's `CAROOT` and uses it instead of
Okhre's own. Add `--replace` when Okhre's CA already signed certificates; they are then
issued again.

## Ports 80 and 443

nginx listens on ports 80 and 443. When another program holds one of them, nginx uses
15080 or 15443 instead, the sites' addresses then carry that port
(`https://shop.test:15443`), and `okhre status` names the program (for example
`httpd.exe`, or Windows' own `http.sys`). Okhre tries 80 and 443 again at every nginx
start. Other
ports can be set in [`etc\app.toml`](root-folder.md#etcapptoml).

## Taking them back

`okhre hosts clear` removes Okhre's block from the hosts file, and `okhre tls untrust`
removes every CA Okhre made from your trusted certificates (it works without the agent).
`okhre uninstall` takes back these and the rest; see [Removing Okhre](removing.md).
