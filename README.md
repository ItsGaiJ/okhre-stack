<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo.svg" alt="" width="36" height="36">
  </picture>
  Ochre Stack
</h1>

A native, open-source local development environment for Windows (PHP, Composer, nginx,
MySQL, Redis, Mailpit, RustFS), written in Rust with a Slint GUI.

Status: **Phase 4**, the public release, is under way: the programs now start on a PC
without the Visual C++ runtime, carry their icon and version, and refuse a root whose path
they cannot read.
Phases 0 (technical spikes), 1 (downloads, projects, local domains with HTTPS), 2
(the PHP dispatcher, MySQL, Redis, Mailpit, RustFS, Xdebug) and 3 (a site's processes and
schedules, Composer, the PATH shim, `.ochre.toml`, `ochre doctor`, the tray icon,
autostart and styles) are done. Not ready for others to use yet.

What works today:

- An agent that supervises nginx and a pool of `php-cgi` processes: restarts on crash
  with backoff, picks another port when one is busy, and takes every child down with
  it when it dies (Windows Job Object). A service counts as running only while the
  process Ochre started is the one listening on its port.
- A dispatcher in front of each PHP version's `php-cgi` processes: a request goes to a
  free process, more start while all are busy (up to `max`), and extra ones stop after
  being idle. A PHP script that calls its own site no longer hangs as long as a process
  is free, and settings or a new build apply after the current requests, without dropping one.
- nginx config generated from templates, checked with `nginx -t` before it replaces
  the running one.
- PHP versions downloaded from php.net (`ochre php install 8.4`) and nginx from its
  GitHub releases (`ochre nginx install`), checked against the published SHA-256, updated
  with an automatic rollback when the new build does not start, and builds placed by hand
  under `bin\php\` or `bin\nginx\` picked up as they are.
- Xdebug per PHP version (`ochre php xdebug 8.4 on`): php.net's build for that version is
  downloaded once, and the version's `php-cgi` processes restart with it once their
  current request ends. Off by default; off unloads it and keeps the download for next time.
- Composer (`ochre composer install`): slot `2` follows the current 2.x and `2.2` the
  LTS, side by side. Each phar is checked against its SHA-256 and its signature by
  Composer's release key, through Windows' own cryptography.
- `php` and `composer` in terminals that follow each project's PHP version (`ochre shim
  on`): one entry first in your own Path, which `ochre shim off` takes out again.
- MySQL (`ochre mysql install 8.4`): every release, checked against MySQL's own GPG
  signature, its data folder set up at the first start, and a copy of
  the data made before every update so a rollback puts it back. `ochre db create shop`
  and `ochre db env shop` give a project its database and how to connect to it.
- Redis, Mailpit (mail caught for testing) and RustFS (S3 storage), each from its
  GitHub releases with the published SHA-256 checked, on 127.0.0.1 only. `ochre service
  on redis` keeps one running, also after a restart; `ochre redis env` shows how to
  connect to it.
- Projects: `ochre project add <folder>` guesses the preset (Laravel, Symfony, WordPress,
  plain PHP or static), the PHP version and a `.test` domain, and serves the folder on its
  own `http://localhost:<port>`. A PHP version runs only while an enabled project uses it.
- A `.ochre.toml` committed with a project sets it up the same way on another computer:
  its preset, PHP version and services, and its processes and schedules, which run only
  once you have read and approved them. `ochre init` writes one.
- Local domains with HTTPS: `ochre hosts sync` puts the projects' domains in the hosts
  file (one UAC prompt), and Ochre's own local CA signs a certificate for each, which
  `ochre tls trust` makes Windows, Edge and Chrome trust for the current Windows user.
- When port 80 is taken, nginx falls back to 15080 and `ochre status` names the program
  holding 80 (`httpd.exe`, or Windows' `http.sys`); 80 is tried again at every nginx start.
- `ochre doctor` checks what usually goes wrong on a machine: the Visual C++ runtime PHP
  needs, other programs on Ochre's ports, the hosts file, the CA's trust and expiry,
  port ranges Windows keeps from programs (Hyper-V, WSL), free disk space and the shim.
  Defender's exclusions cannot be read without admin rights, so it says how to add one.
- A per-user named pipe speaking newline-delimited JSON, and the `ochre` command-line
  client on top of it.
- A small Slint window (`ochre-gui`, one per Windows user) with its own title bar:
  - an overview of what runs and which sites answer;
  - a Sites page to add, edit, switch on and off, open and remove projects;
  - a Commands page to add, edit, start, stop and remove each site's processes (a queue
    worker, `npm run dev`) and its schedules (`php artisan schedule:run` every minute);
  - a Services page to switch services on and off and restart them, as a list or as
    cards, split into *Running* and *Off*, with a log panel under the list. It also holds
    how to connect to each service, MySQL's databases, and Mailpit's and RustFS's web
    pages;
  - a Logs page that follows nginx, a whole PHP pool or a project's processes and
    schedules, with each line's date and time and the process that wrote it;
  - a Versions page to install, update, roll back and remove PHP, Composer, nginx, MySQL,
    Redis, Mailpit and RustFS. It also sets a PHP version's processes, *Allow without a site*
    and Xdebug, and chooses the nginx that serves every site;
  - a button to start the agent.

  Four styles (Ochre, Flat, Crisp, Glass), each in light and dark; a compact or
  comfortable density; a sidebar or a top bar; English and French.
- A tray icon in the notification area: a click or its menu opens the window, and its
  menu also quits. Settings › *Start with Windows* (off by
  default) starts it at sign-in with the agent and no window.

## Requirements

- Windows 10 or 11, x64. Ochre's own programs carry their C runtime and need nothing else.
- The Visual C++ Redistributable (x64), needed by PHP. When it is missing, `ochre doctor`,
  the error and the window's *Open the download page* give
  [Microsoft's page](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist).
- To build: Rust (the version in `rust-toolchain.toml` installs itself).

## Setting up a root folder

Everything Ochre writes stays in one root folder. Its path may hold only letters A–Z,
digits, spaces and punctuation, such as `C:\Ochre`: MySQL, PHP and nginx cannot read
other characters, so the agent refuses to start in such a folder (`root_path_not_ascii`)
and `ochre agent start` checks it first. On first start the agent writes a commented
`etc\app.toml`. Install nginx and PHP, then add a project:

```powershell
ochre nginx install        # the newest stable nginx
ochre php install 8.4
ochre project add D:\work\shop
```

```
D:\ochre-dev\
  bin\nginx\1.30.8\        installed by `ochre nginx install` (or an nginx.org zip unpacked by hand)
  bin\php\8.4.29\          installed by `ochre php install` (or a php.net zip, x64 NTS, unpacked by hand)
  bin\shim\               php.exe and composer.exe, copied there by the agent at each start
  etc\app.toml
  etc\projects\shop.toml  written by `ochre project add`
  certs\ca\               Ochre's local CA, made for the first project with tls = true
  certs\sites\shop.crt    the project's certificate and key, signed by that CA
```

`etc\app.toml`:

```toml
[nginx]
slot = "1.30"             # optional; default: the highest installed nginx. `ochre nginx use` sets it
http_port = 80            # falls back to 15080 when 80 is taken
https_port = 443          # falls back to 15443 when 443 is taken; used by projects with tls

[php."8.4"]               # optional, only to change the defaults; `ochre php set` writes it
min = 1                   # php-cgi processes always running while 8.4 runs
max = 8                   # at most 9; more start while all are busy
idle = 300                # seconds before an extra process stops
max_requests = 0          # requests before a process is replaced; 0: never
hold = false              # true: `ochre php update` leaves 8.4 alone
run = false               # true: runs even when no enabled project uses it

[php]
default = "8.4"           # optional; PHP for `php` outside projects. Default: the newest installed

[composer]
default = "2"             # optional; the Composer slot `composer` runs. Default: 2, else 2.2
```

With an enabled project and no nginx installed, `ochre status`
shows nginx stopped with `nginx is not installed`. The agent creates the rest
(`etc\nginx`, `etc\php\8.4\php.ini`, `logs`, `run`, `temp`, `downloads`) on first start.
The services' temporary files stay in `temp`: nginx's, MySQL's (`temp\mysql\8.4`) and
PHP's, with its uploads and sessions (`temp\php\8.4`).
A PHP version's `php.ini` is made once from its `php.ini-development`, with curl, exif,
fileinfo, gd, intl, mbstring, mysqli, openssl, pdo_mysql, pdo_sqlite, sodium, sqlite3 and
zip enabled when the build has them; after that it is yours and Ochre never rewrites it.
`conf.d\00-ochre.ini`, read after it and rewritten when needed, sets `extension_dir` and the
temp, upload and session folders; to change one of these, use a file of that `conf.d` that
sorts after it, such as `90-mine.ini`.
Every service binds 127.0.0.1 only. A Phase 0 `app.toml` with `path` under `[nginx]` or
`[php."8.4"]` is refused: remove that line, and the folder in `bin\` is found on its own.
`[[site]]` sections are refused too: add each folder with `ochre project add` instead.

## Projects

Each project is one file, `etc\projects\<id>.toml`, that `ochre project add` writes and
that can be edited by hand (then `ochre reload`):

```toml
name = "shop"
path = "D:/work/shop"
preset = "laravel"
docroot = "public"         # inside path; "" is the folder itself
php = "8.4"
domains = ["shop.test"]
tls = true
enabled = true
local_port = 15101         # http://localhost:15101, given by Ochre from 15100-15299
```

`group` (shown in the GUI; default: the parent folder's name) and `proxy_port` (for the
`proxy` preset) are optional. Paths containing `$ ; { } " ' #` are refused, since nginx
would read them as syntax: rename the folder. A file that does not validate makes only
that project invalid; `ochre project list` says why.

When another program listens on a project's `local_port`, the project is served on its
domains only and `ochre project list` names the program; Ochre never moves that port for
you, and takes it back at the next `ochre reload` once it is free. Removing a project
deletes its certificate; its folder is left as it is.

Presets: `laravel`, `symfony` (`public` as docroot, every unknown path to `index.php`),
`wordpress`, `php`, `static` (no PHP), `proxy` (forwards to `127.0.0.1:<proxy_port>`) and
`custom` (static, for your own snippets). A file `etc\templates\<name>.conf.j2` adds a
preset, or replaces a built-in one of the same name.

To add nginx directives without leaving the preset, put them in
`etc\projects\<id>.d\`: `server.conf` (inside `server {}`), `locations.conf` (after the
preset's `location /`) or `php.conf` (inside the PHP location). The result goes through
`nginx -t` first: a broken snippet leaves the running config alone and the error names
the file and line. `ochre project eject <id>` writes the whole generated config to
`etc\projects\<id>.nginx.conf`, which is then used as it is; `uneject` goes back.

### Processes

A project can run its own processes, such as a queue worker or `npm run dev`. Each one
is a service named `<project>/<name>`, kept in the project file:

```toml
[[process]]
name = "queue"
cmd = "php artisan queue:work"
autostart = true           # starts and stops with the project
restart = "on-failure"     # or "always", "never"
cwd = "frontend"           # optional, a folder inside the project
env = { QUEUE = "high" }   # optional
```

`cmd` runs through `cmd.exe`, without a window, in the project folder (or `cwd`), with
the project's PHP version first on the Path. It counts as running after 2 s. With
`on-failure` a non-zero exit restarts it after a pause and 0 leaves it stopped; `always`
restarts it after any exit; `never` leaves it stopped. Its exit code shows in `ochre
status`. Its log is `logs\projects\<id>\<name>.log`.

Stopping a process ends everything it started (`npm run dev` and its node and esbuild).
Windows has no gentle stop, so a queue worker stopped in the middle of a job loses that
attempt. Disabling or removing the project stops its processes, and enabling it starts
those with `autostart`.

### Schedules

A project can also run commands at set times, like cron. For Laravel, one line runs its
scheduler every minute:

```toml
[[schedule]]
cron = "* * * * *"
cmd  = "php artisan schedule:run"
```

`cron` has five fields in this computer's local time: minute, hour, day of month, month
and day of week (0 or 7 is Sunday). Each is a number, a range (`1-5`), a step (`*/10`,
`0-30/5`), a list (`1,15`) or `*`; names (`mon`) and `@daily` are not read. When both
day fields are set, either one matching is enough, as in cron. The agent checks the
lines of every enabled project at the start of each minute and runs the due ones like a
process that is not restarted: through `cmd.exe` in the project folder, with the
project's PHP version first on the Path. A run still going when its line is due again is
skipped, with a `schedule_skipped` line in the log. Runs missed while the agent was off
or the computer slept are not caught up. When the clocks go back an hour, a line due in
the repeated hour runs once; when they go forward, a line due in the skipped hour does
not run that day.

Each run writes a start line, its output and its exit code with how long it took to
`logs\projects\<id>\schedule.log`, the log `ochre logs <id>/schedule` follows; a process
cannot be named `schedule`. Commands a run leaves running in the background keep running
until they end. The last run of each line shows in `ochre project schedule list` and the
window until the agent restarts.

### Shared settings (.ochre.toml)

A project folder can hold a `.ochre.toml`, committed with the code, so that adding the
folder on another computer sets the project up the same way:

```toml
[project]
preset = "laravel"
docroot = "public"
php = "8.4"
services = ["mysql:8.4", "redis"]
domain = "shop.test"

[[process]]
name = "queue"
cmd = "php artisan queue:work"

[[schedule]]
cron = "* * * * *"
cmd = "php artisan schedule:run"
```

Every key is optional. An unknown key makes the file unusable, and the error names its
line and key; the project itself still works. `[[process]]` takes the same keys as in a
project file.

`ochre project add` reads it. `preset`, `docroot`, `php` and `domain` fill in what the
command line does not give (the domain only when no other project has it), once, when
the folder is added: later changes to them are not read. The PHP version and `services`
that are missing or off are listed with the command that installs or turns on each;
nothing is installed or turned on by itself.

The processes and schedules stay linked to the file, which is read again at every `ochre
reload` and every change to the project. They run only once approved: `ochre project
approve <id>` prints them, then lets them run. The approval is the SHA-256 of each
process's `cmd`, `cwd` and `env` and each schedule's `cmd`, kept as `approved` in the
project file. When the file changes one of these, its commands stop and wait for
approval again; a new cron line, `autostart`, `restart` or name keeps the approval. A
process of the project's own with the same name replaces the shared one, and a schedule
identical to one of its own runs once. Shared commands are changed in the file, not with
`ochre project process` or `schedule`, whose lists show where each one comes from in a
FROM column.

`ochre init <id>` writes the `.ochre.toml` of a project into its folder: its preset, web
root, PHP version, the services switched on, its first domain, its processes and its
schedules. It never writes a process's `env`, which can hold secrets, and says which
processes have one. `--print` shows the file without writing it, and an existing file is
replaced only with `--force`. The commands it writes count as approved.

## Domains and HTTPS

A project's domains reach it once they are in the hosts file. The agent never touches
that file: it writes the wanted list to `run\hosts.wanted`, and `ochre hosts sync` starts
`ochre-helper.exe` through the UAC prompt. The helper checks every domain, rewrites only
the `# BEGIN ochre` … `# END ochre` block, keeps the previous file as `run\hosts.backup`
and flushes the DNS cache. Until then, `ochre project add` and `ochre project list` say
which domains are missing, and the `http://localhost:<port>` address works without them.

A project with `tls = true` and a domain is served on `https://<domain>` too. For the
first one, the agent creates a local CA in `certs\ca\` (ECDSA P-256, valid 10 years, named
after your Windows user and computer) and signs a certificate for the project: its
domains, `*.<domain>` for each, `localhost` and `127.0.0.1`, valid 397 days, issued again
when the domains change or 30 days before it expires. `ochre tls trust` adds the CA to the
current user's trusted roots; Windows asks you to confirm. Edge and Chrome then trust the
sites, and so does Firefox 120 or later once restarted (older versions: set
`security.enterprise_roots.enabled` to `true` in `about:config`). A project with HTTPS
answers on its domains over HTTPS only: their plain `http://` address redirects there. Windows' `curl.exe` checks revocation, which a local CA cannot answer:
use `curl --ssl-no-revoke`.

`certs\ca\ca.key` can sign a certificate for any site, and your browsers would trust it:
keep it to yourself. To use the CA mkcert already installed instead,
`ochre tls import-mkcert` copies it from mkcert's CAROOT (`--replace` when Ochre's CA
already signed certificates; they are issued again).

To remove every trace: `ochre hosts clear` (removes the block), `ochre tls untrust`
(removes every CA Ochre made from the store, and works without the agent), `ochre gui
reset` (removes the window's settings), then delete the root folder.

## Composer

```powershell
ochre composer install       # slot 2: the newest 2.x
ochre composer install 2.2   # the LTS, for PHP older than 7.2.5
```

Composer comes from `getcomposer.org`: each `composer.phar` is checked against the
SHA-256 published beside it and its `.sig`, signed by Composer's *Tags* key, which is
built into Ochre. It goes to `bin\composer\<version>\composer.phar`. Ochre reads its
version with the newest installed PHP, so a PHP version must be installed first. Slot
`2` is the only slot written as a major alone: its update can move to a new minor
(2.11 to 2.12). `2.2` gets only critical security fixes, until 2026-12-31, and says so.
Composer is not a service: it only runs when you call it.

## Terminals

```powershell
ochre shim on          # then open a new terminal
php -v                 # in a project's folder: that project's PHP
ochre which php        # which PHP, and why
ochre shim off
```

`ochre shim on` puts `<root>\bin\shim` first in your own Path (`HKCU\Environment`,
no administrator needed) and tells Windows the environment changed. Terminals opened
after that find Ochre's `php.exe` and `composer.exe` there; terminals already open keep
their old Path. `ochre shim off` takes out that one entry and leaves the rest of the
value, and its type, as it was; when the entry was all there was, the value goes too.
Nothing else in the environment changes.

`php` looks for its version from the current folder up, nearest folder first: a
project at that folder (its `php`), then `.ochre.toml`'s `[project] php`, then
`.php-version` (its first line: `8.4`, or `8.4.28` for 8.4). Outside them it takes
`[php] default` in `etc\app.toml` (`ochre php default 8.4`), else the newest installed
version. It runs with the version's `php.ini` and `conf.d`, as the sites do. `composer`
runs the same way on that PHP, with `[composer] default` (slot `2` when not set), or
the other installed slot when that one needs a newer PHP. Arguments, input, output,
Ctrl+C and the exit code pass through.

Windows reads the machine's Path before yours, so a `php` or `composer` there (from
another stack, or a Composer setup) is still found first. Ochre leaves it in place;
`ochre shim status` and Settings name it. Sites, processes and schedules use Ochre's PHP
all the same. To use Ochre's `php` and `composer` in one window only, with the shim on
or off and nothing saved:

```powershell
$env:Path = 'D:\ochre-dev\bin\shim;' + $env:Path
```

In a Command Prompt: `set "PATH=D:\ochre-dev\bin\shim;%PATH%"`.

The shim adds about 15 ms to `php -v` and 40 ms to `composer --version`.

A project's processes and schedules find the shim first in their Path too, whether or
not it is on.

## MySQL

```powershell
ochre mysql install 8.4    # without a version: the newest LTS line
ochre start mysql-8.4      # or run = true under [mysql."8.4"] in etc\app.toml
ochre db create shop
ochre db env shop          # host, port, database, user, password and URL
```

Each line (`8.4`, `9.7`, `26.10`) is a slot with its own port (15306 for the first) and
data folder, `data\mysql\8.4\`. MySQL's web pages refuse programs they do not know, so
Ochre reads the versions from the release tags of MySQL's GitHub repository
(`mysql/mysql-server`) and downloads each build and its GPG signature from
`cdn.mysql.com`: from `Downloads/`, or from `archives/` once newer patches are out.
Every build is checked against that signature with MySQL's key built into the agent; a
build that fails is deleted and nothing is installed. How long each line gets fixes
ships with Ochre (`crates/core/src/provider/mysql.toml`): a line newer than the ones it
lists is an Innovation line. A zip downloaded by hand installs with
`ochre mysql install --file mysql-8.4.11-winx64.zip`, checked against the `.asc` saved
next to it, or else the one the CDN serves for that version.

At the first start, Ochre writes `etc\mysql\8.4\my.ini` (once; yours to edit) and
`conf.d\00-ochre.cnf` (port, `bind-address = 127.0.0.1`, X Protocol off, folders;
rewritten at every start). mysqld runs on `00-ochre.cnf`, which includes `my.ini` first,
so Ochre's keys win and `my.ini` names no path of the root. Then Ochre initialises the data folder: `root` has no password and
can connect over TCP (`root@127.0.0.1`), as a project does. MySQL's own log is
`logs\mysql-8.4-error.log`, which `ochre logs mysql-8.4` follows.

An update first checks that the drive has room for a copy of the data (its size plus
10%), stops MySQL and copies `data\mysql\8.4\` to `data\mysql\8.4.before-<version>\`,
then starts the new build, which upgrades the data (this can take minutes). When it does
not start, the copy is put back and the old build runs again; the data of the failed
start is kept in `8.4.failed-<version>\`. `ochre mysql rollback 8.4` stops MySQL, puts
the copy back and starts the previous build; the data written since the update is kept
in `8.4.after-<version>\`. Ochre never deletes these folders on its own, except the
`before-` copy once its rollback is gone; `ochre mysql remove 8.4 --delete-data`
deletes them all with the data.

## Redis, Mailpit and RustFS

```powershell
ochre redis install        # without a version: the newest
ochre mailpit install
ochre rustfs install
ochre service on redis     # starts it now and with the agent; off stops it for good
ochre redis env            # host, port, password and URL (also mailpit, rustfs)
```

Each comes from its project's GitHub releases (`redis-windows/redis-windows`,
`axllent/mailpit`, `rustfs/rustfs`), checked against the SHA-256 GitHub publishes for
the file; a release without one is not offered. `ochre service on | off` also works for
`mysql-8.4` and `php84` (a PHP version kept running with no project).

- **Redis** is the Cygwin build. Each `major.minor` is a slot with its own port (15379
  for the first) and data folder, `data\redis\8.12\`. `etc\redis\8.12\redis.conf` is
  written once and is yours. redis-server runs on `00-ochre.conf` (port, `bind
  127.0.0.1`, data folder), rewritten at every start, which includes `redis.conf` first,
  so those keys win. Paths in either
  file are Cygwin paths: `/cygdrive/d/folder` for `D:\folder`. Laravel needs
  `REDIS_CLIENT=predis` unless PHP has the `redis` extension.
- **Mailpit** catches every mail sent to SMTP port 11025; its web UI is
  `http://127.0.0.1:18025`. Mails are kept in `data\mailpit\mailpit.db`.
- **RustFS** answers S3 calls on 15090, with its console on
  `http://127.0.0.1:15091/rustfs/console/`; files are kept in `data\rustfs\`. The key and
  secret are `rustfsadmin` / `rustfsadmin`. `ochre rustfs env` gives the endpoint, keys
  and region, with path-style addressing on, but no bucket: create one in the console.

One Mailpit and one RustFS run at a time: the highest installed version, or `slot` in
`[mailpit]` or `[rustfs]` in `etc\app.toml`, where their ports can be changed too.

## Using it

```powershell
cargo build --workspace
.\target\debug\ochre.exe agent start --root D:\ochre-dev
.\target\debug\ochre.exe status
```

| Command | Does |
| --- | --- |
| `ochre agent run [--root DIR]` | Runs the agent in this console; Ctrl+C stops everything. |
| `ochre agent start [--root DIR]` | Starts the agent in the background. |
| `ochre agent stop` | Stops every service, then the agent, also an agent of another version (from protocol 9 on; an older one says which `ochre.exe` stops it). |
| `ochre status [--json]` | Service, state (`running, busy` for a PHP process serving a request), PID, port, restarts, uptime; then requests waiting for a PHP process, and what keeps a service from running or from its port. |
| `ochre start \| stop \| restart <name>` | A service (`php84-2`, `shop/queue`), a group (`php84`) or `all`. |
| `ochre reload` | Re-reads `etc\app.toml` and the project files and applies them without a full restart. |
| `ochre project add <folder> [--id] [--preset] [--php] [--domain]...` | Adds a folder as a project and prints its addresses; whatever is not given is guessed. |
| `ochre project list \| show <id> [--json]` | Projects with their state, preset, PHP version, address and folder. |
| `ochre project enable \| disable <id>` | Serves a project or stops serving it; a PHP version with no enabled project left stops. |
| `ochre project remove <id>` | Forgets a project; its folder, snippets and ejected config stay on disk. |
| `ochre project eject \| uneject <id>` | Switches between the preset and a hand-edited `<id>.nginx.conf`. |
| `ochre project open <id>` | Opens the project's first address in the default browser. |
| `ochre project approve <id>` | Prints the commands of the project's `.ochre.toml`, then lets them run; see [Shared settings](#shared-settings-ochretoml). |
| `ochre init <id> [--force] [--print] [--json]` | Writes the project's `.ochre.toml` into its folder; `--print` only shows it. |
| `ochre project process add <id> <name> --cmd "…" [--autostart] [--restart on-failure\|always\|never] [--cwd DIR] [--env NAME=VALUE]...` | Adds a process to a project; see [Processes](#processes). |
| `ochre project process remove <id> <name>` | Stops a process and removes it from the project. |
| `ochre project process list <id> [--json]` | A project's processes with their state, autostart, restart, command and where each comes from (its own or `.ochre.toml`). |
| `ochre project schedule add <id> "<cron>" --cmd "…"` | Adds a schedule to a project; see [Schedules](#schedules). |
| `ochre project schedule remove <id> <n>` | Removes the schedule numbered `n` in `schedule list`. |
| `ochre project schedule list <id> [--json]` | A project's schedules with their number, line, last run (local time), exit code (`running` during a run), command and where each comes from. |
| `ochre project schedule run <id> <n>` | Runs a schedule now, due or not; its output goes to `<id>/schedule`. |
| `ochre hosts status [--json]` | Which projects' domains are missing from the hosts file, and which entries are left over. |
| `ochre hosts sync \| clear` | Writes the domains into the hosts file, or removes Ochre's block; asks for admin rights. |
| `ochre tls status [--json]` | Where the CA is and whether Windows trusts it. |
| `ochre tls trust \| untrust` | Trusts Ochre's CA for the current Windows user, or removes it; Windows asks to confirm. |
| `ochre tls import-mkcert [--replace]` | Uses mkcert's CA instead of Ochre's own. |
| `ochre logs <service> [-n 100] [-f] [--json]` | Last lines of a service's log, each with its date and time on this computer's clock; `-f` keeps following. nginx's log includes its `error.log` and `access.log` lines. |
| `ochre php list [--json]` | Installed PHP versions: active patch, other patches, previous, used by, processes (`1-8`), Xdebug (its version, or `off`); `(always on)` when `run` is set. |
| `ochre php set <8.4> [--min N] [--max N] [--idle SECONDS] [--run \| --no-run] [--json]` | Changes a version's `php-cgi` processes in `etc\app.toml` (comments kept) and applies them at once, without a restart. `--run` keeps the version running with no project. |
| `ochre php xdebug <8.4> on \| off [--unverified] [--json]` | Loads Xdebug into a PHP version or removes it; the version's processes restart once their current request ends. The first `on` downloads the newest Xdebug php.net built for that version into `bin\pecl\xdebug\`, which needs `--unverified`: php.net publishes no checksum for it. A request starts debugging with the `XDEBUG_TRIGGER` cookie, GET or POST value, while your editor listens on 127.0.0.1:9003. |
| `ochre php available [--all] [--json]` | What php.net offers, with each version's support state. |
| `ochre php install <8.4\|8.4.29> [--unverified]` | Downloads, verifies and registers PHP. Old patches have no published checksum and need `--unverified`. |
| `ochre php install --file <zip> [--unverified]` | Installs a zip downloaded from php.net, named as php.net names it; it is checked against the published SHA-256 like a download, and left where it is. |
| `ochre php update <8.4> [--unverified]` | Installs the newest patch and switches to it; rolls back when it does not start. The old patch stays 7 days. |
| `ochre php rollback <8.4>` | Switches back to the patch active before the last update. |
| `ochre php remove <8.4>` | Uninstalls a version no enabled project uses; folders placed by hand are left on disk. |
| `ochre nginx list \| available \| install [--file <zip>] \| update \| rollback \| remove` | The same for nginx, from its GitHub releases. Slots are nginx's branches: 1.30 stable (even), 1.31 mainline (odd). `install` without a version takes the newest stable; older branches get a warning. `list` marks the version that runs as `(in use)`. |
| `ochre nginx use <slot> [--json]` | One nginx serves every project: this sets `[nginx] slot` in `etc\app.toml` (comments kept) and restarts nginx from that version. Removing that version clears the setting. |
| `ochre mysql list \| available \| install [--file <zip>] \| update \| rollback \| remove` | The same for MySQL, from the list built into Ochre; see [MySQL](#mysql). Innovation lines and 8.0 get a warning. `remove --delete-data` asks for the version to be typed and also deletes the copies updates left. |
| `ochre db list \| create \| drop [--mysql 8.4] <name>` | A MySQL version's databases (the only installed one when `--mysql` is left out). Names are `a-z`, `0-9` and `_`. `drop` asks for the name to be typed. MySQL must be running. |
| `ochre db env <name> [--mysql 8.4]` | Prints how to connect to that database: host, port, database, user, password and URL. |
| `ochre db open <name> [--with heidisql\|dbeaver\|tableplus]` | Opens the database in HeidiSQL or DBeaver, connected; TablePlus has no way to be told, so it only starts. |
| `ochre composer list \| available \| install [2\|2.2] [--file <phar>] \| update \| rollback \| remove` | The same for Composer; see [Composer](#composer). `--file` takes a `composer.phar` from getcomposer.org and the `.sig` next to it, else the one published for that version. |
| `ochre shim on \| off \| status [--json]` | Puts `<root>\bin\shim` first in your Path, takes it out, or says whether it is there and first; see [Terminals](#terminals). |
| `ochre php default [<8.4> \| --clear] [--json]` | The PHP version `php` runs outside projects (`[php] default` in `etc\app.toml`); without either, shows it. Removing that version clears it. |
| `ochre which php \| composer [--json]` | What `php` or `composer` runs in the current folder, and why. Works without the agent. |
| `ochre doctor [--json]` | One line per check: every installed PHP starts (the Visual C++ runtime), who else holds 80, 443 or a service's port, the hosts file, Ochre's CA (trusted, days left), Windows' excluded port ranges, free space on the root's drive, the shim in your Path, and how to exclude the root from Defender. Each is `ok`, `info`, `warning` or `problem`; exit code 1 when any is a problem. Changes nothing. |
| `ochre redis \| mailpit \| rustfs list \| available \| install [--file <zip>] \| update \| rollback \| remove` | The same for Redis (slots `8.12`), Mailpit and RustFS, from their GitHub releases; see [Redis, Mailpit and RustFS](#redis-mailpit-and-rustfs). |
| `ochre redis \| mailpit \| rustfs env [<slot>]` | Prints how to connect to it (host, port and URL; RustFS's endpoint, keys and region); Redis takes a slot when more than one is installed. |
| `ochre service on \| off <name>` | `mysql-8.4`, `redis-8.12`, `mailpit`, `rustfs` or `php84` (`mysql` or `redis` alone when one version is installed): starts it now and with the agent, or stops it and keeps it stopped. Sets `run` in `etc\app.toml`. |
| `ochre rescan [--json]` | Registers builds copied into `bin\php\`, `bin\nginx\` or another tool's `bin` folder by hand. |
| `ochre gui` | Opens the window, or brings the open one to the front. |
| `ochre gui reset` | Deletes the window's settings (`%APPDATA%\Ochre Stack\gui.toml`); the window opens with the defaults. Works without the agent. |

The root can also come from the `OCHRE_ROOT` environment variable. Exit codes:
0 success, 1 error reported by the agent, 2 agent not running (or its pipe belongs to
another Windows user), 3 usage error.

When the agent cannot start, `ochre agent start` and the window's *Start agent* say
why; for a broken `app.toml`, with the file, the line and the key. When another version
of the agent runs, the window says so and offers *Restart the agent*, which stops it and
starts its own.

`.\target\debug\ochre-gui.exe` (or `ochre gui`) opens the window. It connects to the
running agent, or offers to start it (the agent then reads its root from `OCHRE_ROOT` or
its own folder). Each Windows user has one window: opening it again brings the open one
to the front. Closing the window hides it in the tray; clicking the tray icon or `ochre
gui` shows it again. *Quit* in the tray menu closes the window and the icon and leaves the
agent and its services running. `ochre-gui.exe --tray` starts with the icon only, and
starts the agent if it is not running; *Start with Windows* writes that command line to
the "Ochre Stack" value of `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, and
turning it off deletes the value.

The first start asks for a style, one card per style with a small preview: Ochre (soft
cards, the default), Flat (rows straight on the window, no shadows), Crisp (small corners,
thin edges) or Glass (translucent panels over warm glows). A click shows it on the whole
window and *Continue* keeps it. Settings › Appearance changes it later, with the *Theme* (light, dark
or the system's), the *Density* (*Comfortable* gives rows, buttons and gaps more room than
*Compact*; the text keeps its size) and the *Navigation* (sidebar or top bar). A style
changes only how the window looks, never where things are.

*Add site* on the Sites page opens a form: choose the site's folder with *Browse…* (or
type its path and press Enter), and the rest is filled in from the folder (name, preset,
web root, PHP version, domains, HTTPS), every field editable. Problems show under the
field they are about. When a saved site has domains missing from the hosts file, the
window offers *Update hosts*, which starts `ochre-helper.exe` through the UAC prompt like
`ochre hosts sync`. A notice at the top of a page shows what concerns that page, the most
important first: on Sites, the hosts file out of date (*Update hosts*) or Ochre's CA not
trusted (*Trust*, like `ochre tls trust`); on Services, a blocked service or a setting that
needs a restart (*Restart*); on Versions, an update rolled back. *Open*
goes to the site's first domain once the hosts file has it, else to
`http://localhost:<port>`.

The Commands page lists each site's processes with their state (and exit code),
*Restart*, their log and an on/off switch; their … menu has *Edit* and *Remove*. A site
folds to one line that says how many of its processes run. In a narrow window the page
scrolls sideways (Shift + wheel, or the bar at the bottom). *Add a process* (at the top,
by a site, or in the site's … menu on the Sites page) asks for the name, command,
folder, when to restart it and whether it starts with the site. The Sites page shows how
many of a site's processes run and how many schedules it has, and opens the Commands
page; the overview counts them, and a failing one shows under *Need attention*.
Processes are not services: the Services page does not list them. The Logs page follows
them together or one at a time.

A site's schedules are listed under its processes: what the line means (*Every minute*,
*Every day at 02:30*, *Custom*), the last run (its dot red when it failed), the line and the
command, *Run now*, the log and a … menu with *Edit* and *Remove*. *Add a schedule* (at
the top, in the + menu by a site, or in the site's … menu on the Sites page) asks for
when (every minute, every hour at a minute, every day at a time, every week on a day at
a time, or a custom cron line) and the command. Either asks which site only from the top
button when there are several. The schedule log shows on the Logs page under
*Schedules*, beside the site's processes.

When the folder has a `.ochre.toml`, the *Add site* form says it was filled in from it,
lists what the file asks for that is missing, each with *Install* or *Turn on*, and shows
its commands with a switch, *Run these commands: I have read them*. On the Commands page
the file's processes and schedules carry a *Shared* mark and have no … menu; while they
wait for approval they are greyed out under *Review*, which shows them with *Approve*.
The site's … menu on the Sites page has *Share settings (.ochre.toml)*: it shows the file
before writing it, and *Replace* when there is one already.

The Versions page has a section per tool:

- It checks for new versions only when asked (*Check for new versions*).
- It says what each install, update, rollback or removal did.
- It asks before installing a build with no published checksum or signature, and before
  Xdebug's first download.
- MySQL's lines are marked *LTS* or *Innovation*.
- The nginx that serves every site is marked *in use*; *Use this version* on another one
  does what `ochre nginx use` does.
- A PHP version shows its processes (*Change* edits min, max and idle, like
  `ochre php set`), and has switches for *Allow without a site* and *Xdebug*. A version
  allowed without a site shows on the Services page even when no enabled site needs it,
  with a switch that keeps it running (`ochre php set --run`); turning *Allow* off also
  turns that off. The window keeps this setting; the agent knows only `run`.
- Removing MySQL, Redis, Mailpit or RustFS keeps its data unless you choose to delete
  it and type its name.

On the Services page, MySQL, Redis, Mailpit and RustFS have their run switch (`ochre
service on | off`), their ports, and a … menu:

- *Connection details* shows what `ochre <tool> env` prints, each value with its own
  *Copy*.
- *Open the web UI* (Mailpit) and *Open the console* (RustFS).
- *Databases* (MySQL) creates and drops databases, gives each one's connection
  details, and opens them in HeidiSQL, DBeaver or TablePlus when installed.

A PHP pool shows how many processes are busy and how many requests wait. A service that
cannot start because another program holds its port names that program.

Settings › *Use Ochre's PHP in terminals* does what `ochre shim on` and `off` do, and
says when a `php` or `composer` in the machine's Path comes first. *PHP outside sites*
is `ochre php default`.

Settings › Advanced › *Install from a file* adds *Install from a file* next to *Back* in
the list of versions on offer (`--file`): a Windows file dialog opening in Downloads. When MySQL's servers
refuse the download, the notice offers it with *Open the download page*, whatever the
setting.

Settings › Advanced › *Show maintenance actions* adds *Rescan bin folder* to the Versions
page (`ochre rescan`), and to Settings *Remove Ochre's domains* (`ochre hosts clear`) and
*Stop trusting* (`ochre tls untrust`); each asks first.

The window's own settings (language, style, theme, density, navigation, list or cards,
advanced options) are kept per Windows user in `%APPDATA%\Ochre Stack\gui.toml`;
Settings › *Reset window settings* or `ochre gui reset` puts them back to the defaults and
deletes the file, so the window asks for a style again. Outside the root folder, Ochre
writes only that file, the hosts file's block, its CA in the current user's certificate
store, its one entry in your Path while the shim is on, the *Start with Windows* value
while that is on, and a project's `.ochre.toml` when you ask for it.

## Development

```powershell
cargo build --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo fmt
cargo deny check
```

GUI translations live in `crates/gui/lang/<lang>/LC_MESSAGES/ochre-gui.po` and are
built into the exe. After changing strings in `crates/gui/ui`, list them with
`slint-tr-extractor --no-default-translation-context crates/gui/ui/*.slint -o ochre-gui.pot`
(`cargo install slint-tr-extractor`) and update the `.po` files.

Tests marked `#[ignore]` need a running agent serving the fixture folder
(`tests/fixtures/www`) as the project `spike` and are run by hand, for example:

```powershell
$env:OCHRE_ROOT = 'D:\ochre-dev'
cargo test -p ochre-agent --test pipe -- --ignored --test-threads 1
```

A debug build reads `OCHRE_TEST_NAME` (letters, digits and dashes): its agent, `ochre`
and window then add that name to their pipes and job object, so a test agent runs beside
your own. A release build ignores it.

The service framework's test starts its own agent on a temporary root with a fake
Mailpit, so no other agent may be running:

```powershell
cargo build -p ochre-agent --example fake_mailpit
cargo test -p ochre-agent --test services -- --ignored
```

MySQL's lines (`crates/core/src/provider/mysql.toml`) are updated by hand when MySQL
releases a new LTS line or ends one; new patches need no change.

| Crate | Role |
| --- | --- |
| `agent` | Owns every process and all state; serves the pipe. |
| `cli` | `ochre.exe`, a thin client. |
| `gui` | `ochre-gui.exe`, the Slint window; a thin client. |
| `proto` | Messages shared by agent and clients. |
| `core` | Config, ports, templates, state machine; no OS code. |
| `platform` | All Win32 code: job object, pipe security, process launch. |
| `helper` | Reserved for elevated one-off tasks. |

Every program is built with its C runtime linked in (`.cargo/config.toml`) and carries
the icon and version information from `assets/` (`crates/windows-resource.rs`); CI checks
that none imports the runtime. `assets/logo.svg` is the logo; `assets/ochre.ico` holds
the tile at 16 to 256 px, from `icon-16.svg` to `icon-32.svg` for the small sizes and
`icon.svg` for the others.
| `shim` | `ochre-shim.exe`, copied as `php.exe` and `composer.exe` into `bin\shim`. |

## Licence

Copyright © 2026 ItsGaiJ. Licensed under [GPL-3.0-or-later](LICENSE).

The GUI bundles the [Inter](https://github.com/rsms/inter) font, © The Inter Project
Authors, under the SIL Open Font License 1.1 ([crates/gui/fonts/OFL.txt](crates/gui/fonts/OFL.txt)).
