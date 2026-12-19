# Sites

A site is a project folder that Okhre serves. The window calls them sites, and the
`okhre project` commands call them projects.

![The Sites page](images/sites.png)

## Adding a site

In the window, *Add site* on the Sites page opens a form. Choose the site's folder with
*Browse…*, or type its path and press Enter, and the rest is filled in from the folder:
name, preset, web root, PHP version, domains and HTTPS. Every field can be changed, and
problems show under the field they are about.

In a terminal:

```powershell
okhre project add D:\work\shop
```

It guesses the preset, the PHP version and a `.test` domain, unless `--preset`, `--php`
or `--domain` gives them, and prints the site's addresses. The site is served at once on
its own `http://localhost:<port>`. Its domain answers once it is in the hosts file; see
[Domains and HTTPS](domains-and-https.md).

`okhre project open shop`, or *Open* in the window, opens the site's first domain once
the hosts file has it, else its `localhost` address.

A PHP version runs only while an enabled site uses it, and nginx only while a site is
enabled. A folder with no `.php` file at its top level is added as a static site, which
needs no PHP; `--preset php` or the form's *Preset* changes that.

To run Composer, Artisan or any other command for a site, *Open a terminal* in its …
menu opens PowerShell in its folder; see
[Composer and terminals](composer-and-terminals.md#a-terminal-for-one-site).

## The project file

Each site is one file, `etc\projects\<id>.toml`, which `okhre project add` writes. You
can edit it by hand, then run `okhre reload`:

```toml
name = "shop"
path = "D:/work/shop"
preset = "laravel"
docroot = "public"         # inside path; "" is the folder itself
php = "8.4"
domains = ["shop.test"]
tls = true
enabled = true
local_port = 15101         # http://localhost:15101, given by Okhre from 15100-15299
```

`group` (shown in the window; default: the parent folder's name) and `proxy_port` (for
the `proxy` preset) are optional. A path containing `$ ; { } " ' #` is refused, since
nginx would read those characters as its own syntax: rename the folder. A file with a
mistake makes only that site invalid, and `okhre project list` says why.

## Presets

| Preset | Serves |
| --- | --- |
| `laravel`, `symfony` | `public` as the web root; every unknown path goes to `index.php`. |
| `wordpress` | A WordPress folder. |
| `php` | Plain PHP. |
| `static` | Files only, without PHP. |
| `proxy` | Forwards every request to `127.0.0.1:<proxy_port>`. |
| `custom` | Static, for your own nginx snippets. |

A file `etc\templates\<name>.conf.j2` adds a preset, or replaces a built-in one of the
same name.

## Your own nginx directives

To add nginx directives and keep the preset, put them in `etc\projects\<id>.d\`:

- `server.conf`, inside `server {}`;
- `locations.conf`, after the preset's `location /`;
- `php.conf`, inside the PHP location.

Every change goes through `nginx -t` first: a broken snippet leaves the running
configuration alone, and the error names the file and the line.

`okhre project eject <id>` writes the whole configuration Okhre made for the site to
`etc\projects\<id>.nginx.conf`, which is then used as it is. `okhre project uneject <id>`
goes back to the preset.

## Ports

Each site gets its own `local_port`, from 15100 to 15299. When another program listens on
it, the site is served on its domains only and `okhre project list` names that program.
Okhre does not move the port for you; it takes it back at the next `okhre reload` once it
is free.

## Turning a site off, and removing it

`okhre project disable <id>` stops serving a site, and `enable` serves it again; a PHP
version with no enabled site left stops. Disabling a site also stops its
[processes](processes-and-schedules.md), and enabling it starts those set to start with it.

`okhre project remove <id>`, or *Remove* in the site's … menu, forgets the site and
deletes its certificate. Its folder, snippets and ejected configuration stay on disk.
