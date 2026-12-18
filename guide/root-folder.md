# The root folder and its settings

Everything Okhre installs and writes stays in one root folder:

```
C:\Okhre\
  okhre*.exe              the programs
  bin\nginx\1.30.8\       installed by `okhre nginx install`, or an nginx.org zip unpacked by hand
  bin\php\8.4.29\         installed by `okhre php install`, or a php.net zip (x64 NTS) unpacked by hand
  bin\shim\               php.exe and composer.exe, copied there by the agent at each start
  etc\app.toml            Okhre's settings
  etc\projects\shop.toml  a site, written by `okhre project add`
  etc\php\8.4\php.ini     each PHP version's settings
  certs\ca\               Okhre's local CA, made for the first site with HTTPS
  certs\sites\shop.crt    a site's certificate and key, signed by that CA
  data\                   the databases and the other services' data
  logs\                   the services' logs
```

The agent makes the rest (`etc\nginx`, `run`, `temp`, `downloads`) at its first start.
The services' temporary files stay in `temp`: nginx's, MySQL's (`temp\mysql\8.4`) and
PHP's, with its uploads and sessions (`temp\php\8.4`).

The programs use the folder they are in. `--root <folder>`, or the `OKHRE_ROOT`
environment variable, chooses another one.

## etc\app.toml

At its first start the agent writes a commented `etc\app.toml`. Every setting in it is
optional:

```toml
[nginx]
slot = "1.30"             # default: the highest installed nginx. `okhre nginx use` sets it
http_port = 80            # falls back to 15080 when 80 is taken
https_port = 443          # falls back to 15443 when 443 is taken; used by sites with HTTPS

[php."8.4"]               # only to change the defaults; `okhre php set` writes it
min = 1                   # php-cgi processes always running while 8.4 runs
max = 8                   # at most 9; more start while all are busy
idle = 300                # seconds before an extra process stops
max_requests = 0          # requests before a process is replaced; 0: never
hold = false              # true: `okhre php update` leaves 8.4 alone
run = false               # true: runs even when no enabled site uses it

[php]
default = "8.4"           # PHP for `php` outside projects. Default: the newest installed

[composer]
default = "2"             # the Composer slot `composer` runs. Default: 2, else 2.2
```

MySQL, Redis, Mailpit and RustFS have their own sections; see [MySQL](mysql.md) and
[Redis, Mailpit and RustFS](services.md). `okhre reload` applies a change without
restarting everything. When the file has a mistake, the agent does not start, and
`okhre agent start` and the window name the file, the line and the key.

## Outside the root folder

Okhre writes only these, each when you ask for it:

- the window's own settings, in `%APPDATA%\Okhre Stack\gui.toml`;
- the `# BEGIN okhre` block of the hosts file, with your admin rights
  ([Domains and HTTPS](domains-and-https.md));
- its local CA in your Windows user's trusted certificates;
- one entry in your Path while `okhre shim on` is set
  ([Composer and terminals](composer-and-terminals.md));
- the *Start with Windows* value, while it is on ([The window](window.md));
- a project's `.okhre.toml`, from `okhre init` or *Share settings*
  ([Sharing a project's setup](sharing.md));
- with the installer: the Start menu shortcut, the desktop one if ticked, and the entry
  in *Installed apps*.

Okhre never edits any other file in a project's folder, such as its `.env`.
[`okhre uninstall`](removing.md) takes all of these back.
