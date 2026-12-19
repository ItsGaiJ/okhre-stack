# Installing, updating and rolling back versions

Every tool Okhre runs has the same commands, and a section on the window's Versions page:

```powershell
okhre php available        # what can be installed
okhre php install 8.4
okhre php list             # what is installed
okhre php update 8.4       # the newest patch, with a rollback if it does not start
okhre php rollback 8.4
okhre php remove 8.4
```

`nginx`, `mysql`, `composer`, `redis`, `mailpit` and `rustfs` take the same verbs in
place of `php`.

![The Versions page](images/versions.png)

## Where the files come from

| Tool | Source | Checked against |
| --- | --- | --- |
| PHP | php.net | the SHA-256 php.net publishes |
| Xdebug | php.net | nothing is published: Okhre asks first ([PHP](php.md#xdebug)) |
| nginx | nginx's GitHub releases | the SHA-256 GitHub publishes |
| MySQL | `cdn.mysql.com` | MySQL's GPG signature ([MySQL](mysql.md)) |
| Composer | `getcomposer.org` | its SHA-256 and its signature by Composer's key ([Composer](composer-and-terminals.md)) |
| Redis, Mailpit, RustFS | their GitHub releases | the SHA-256 GitHub publishes |

Every download is over HTTPS and is checked before it is unpacked; a file that fails is
deleted and nothing is installed. php.net publishes no checksum for PHP's old patches or
for Xdebug: those need `--unverified`, and the window asks first. A Redis, Mailpit or
RustFS release without a checksum is not offered.

Okhre looks for new versions only when you ask: `okhre <tool> available`, or *Check for
new versions* in the window.

## Updates and rollbacks

`update` installs the newest patch of a version and switches to it. When the new build
does not start, Okhre switches back on its own and says so. `rollback` switches back to
the patch that was active before the last update; PHP keeps it for 7 days. `install` on a
version that is already there puts its newest patch beside the active one without switching
to it; `update` then switches.
`hold = true` under a PHP version in [`etc\app.toml`](root-folder.md#etcapptoml) makes
`okhre php update` leave it alone.

MySQL also copies its data before each update; see [MySQL](mysql.md#updates-and-rollback).

`remove` uninstalls a version; a PHP version only once no enabled site uses it, and a
folder you placed by hand stays on disk. Removing MySQL, Redis, Mailpit or RustFS keeps
its data unless you ask to delete it.

## nginx

One nginx serves every site. Its slots are nginx's branches: 1.30 is stable (even), 1.31
mainline (odd). `okhre nginx install` without a version takes the newest stable, and older
branches get a warning. `okhre nginx use 1.31`, or *Use this version* in the window, sets
`[nginx] slot` in `etc\app.toml` and restarts nginx from that version; `okhre nginx list`
marks the one in use. Removing that version clears the setting.

## Files you downloaded yourself

`install --file` installs a file downloaded by hand, checked like a download:

```powershell
okhre php install --file php-8.4.29-nts-Win32-vs17-x64.zip
okhre mysql install --file mysql-8.4.11-winx64.zip
okhre composer install --file composer.phar
```

A PHP zip must keep the name php.net gives it, and is left where it is. In the window,
Settings › Advanced › *Install from a file* adds *Install from a file* to the list of
versions on offer.

A build copied by hand into `bin\php\`, `bin\nginx\` or another tool's `bin` folder is
used as it is: `okhre rescan`, or *Rescan bin folder* with Settings › Advanced › *Show
maintenance actions*, registers it.
