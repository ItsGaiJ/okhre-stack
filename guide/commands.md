# Command reference

Run `okhre` in the root folder (`.\okhre` in PowerShell), or add that folder to your Path.
`okhre help <command>` describes each command and its options. Commands that take
`--json` print the raw result instead of a table.

The root folder is the one `okhre.exe` is in, unless `--root` or the `OKHRE_ROOT`
environment variable names another. The exit codes are listed in
[When something goes wrong](troubleshooting.md#exit-codes).

## Agent and services

| Command | Does |
| --- | --- |
| `okhre agent run [--root DIR]` | Runs the agent in this console; Ctrl+C stops everything. |
| `okhre agent start [--root DIR]` | Starts the agent in the background. |
| `okhre agent stop` | Stops every service, then the agent, also an agent of another Okhre version. |
| `okhre status [--json]` | Service, state (`running, busy` for a PHP process serving a request), process id, port, restarts, uptime; then requests waiting for a PHP process, and what keeps a service from running or from its port. |
| `okhre start \| stop \| restart <name>` | A service (`php84-2`, `shop/queue`), a group (`php84`) or `all`. |
| `okhre reload` | Reads `etc\app.toml` and the project files again and applies them without a full restart. |
| `okhre logs <service> [-n 100] [-f] [--json]` | The last lines of a service's log, each with its date and time on this computer's clock; `-f` keeps following. nginx's log includes its `error.log` and `access.log` lines. |
| `okhre service on \| off <name>` | `mysql-8.4`, `redis-8.12`, `mailpit`, `rustfs` or `php84` (`mysql` or `redis` alone when one version is installed): starts it now and with the agent, or stops it and keeps it stopped. Sets `run` in `etc\app.toml`. |
| `okhre doctor [--json]` | Checks the PC for what usually goes wrong; see [okhre doctor](troubleshooting.md#okhre-doctor). Changes nothing. |
| `okhre update [--json]` | Your version, the newest published release and its page; see [Updating Okhre](install.md#updating-okhre). Downloads nothing. |

## Sites

| Command | Does |
| --- | --- |
| `okhre project add <folder> [--id] [--preset] [--php] [--domain]...` | Adds a folder as a site and prints its addresses; whatever is not given is guessed. |
| `okhre project list \| show <id> [--json]` | Sites with their state, preset, PHP version, address and folder. |
| `okhre project enable \| disable <id>` | Serves a site or stops serving it; a PHP version with no enabled site left stops. |
| `okhre project remove <id>` | Forgets a site; its folder, snippets and ejected configuration stay on disk. |
| `okhre project eject \| uneject <id>` | Switches between the preset and a hand-edited `<id>.nginx.conf`; see [Sites](sites.md#your-own-nginx-directives). |
| `okhre project open <id>` | Opens the site's first address in the default browser. |
| `okhre project process add <id> <name> --cmd "…" [--autostart] [--restart on-failure\|always\|never] [--cwd DIR] [--env NAME=VALUE]...` | Adds a process to a site; see [Processes](processes-and-schedules.md#processes). |
| `okhre project process remove <id> <name>` | Stops a process and removes it from the site. |
| `okhre project process list <id> [--json]` | A site's processes with their state, autostart, restart, command, and where each comes from (its own or `.okhre.toml`). |
| `okhre project schedule add <id> "<cron>" --cmd "…"` | Adds a schedule to a site; see [Schedules](processes-and-schedules.md#schedules). |
| `okhre project schedule remove <id> <n>` | Removes the schedule numbered `n` in `schedule list`. |
| `okhre project schedule list <id> [--json]` | A site's schedules with their number, line, last run (local time), exit code (`running` during a run), command, and where each comes from. |
| `okhre project schedule run <id> <n>` | Runs a schedule now, due or not; its output goes to `<id>/schedule`. |
| `okhre project approve <id>` | Prints the commands of the site's `.okhre.toml`, then lets them run; see [Sharing a project's setup](sharing.md). |
| `okhre init <id> [--force] [--print] [--json]` | Writes the site's `.okhre.toml` into its folder; `--print` only shows it. |

## Domains and HTTPS

| Command | Does |
| --- | --- |
| `okhre hosts status [--json]` | Which sites' domains are missing from the hosts file, and which entries are left over. |
| `okhre hosts sync \| clear` | Writes the domains into the hosts file, or removes Okhre's block; asks for admin rights. |
| `okhre tls status [--json]` | Where the CA is, and whether Windows trusts it. |
| `okhre tls trust \| untrust` | Trusts Okhre's CA for your Windows user, or removes it; Windows asks you to confirm. |
| `okhre tls import-mkcert [--replace]` | Uses mkcert's CA instead of Okhre's own. |

## PHP

| Command | Does |
| --- | --- |
| `okhre php list [--json]` | Installed PHP versions: active patch, other patches, previous, used by, processes (`1-8`), Xdebug (its version, or `off`); `(always on)` when `run` is set. |
| `okhre php available [--all] [--json]` | What php.net offers, with each version's support state. |
| `okhre php install <8.4\|8.4.29> [--unverified]` | Downloads, checks and registers PHP. Old patches have no published checksum and need `--unverified`. |
| `okhre php install --file <zip> [--unverified]` | Installs a zip downloaded from php.net, named as php.net names it, checked against the published SHA-256 like a download, and left where it is. |
| `okhre php update <8.4> [--unverified]` | Installs the newest patch and switches to it; rolls back when it does not start. The old patch stays 7 days. |
| `okhre php rollback <8.4>` | Switches back to the patch active before the last update. |
| `okhre php remove <8.4>` | Uninstalls a version no enabled site uses; folders placed by hand stay on disk. |
| `okhre php set <8.4> [--min N] [--max N] [--idle SECONDS] [--run \| --no-run] [--json]` | Changes a version's `php-cgi` processes in `etc\app.toml` (comments kept) and applies them at once, without a restart. `--run` keeps the version running with no site. |
| `okhre php xdebug <8.4> on \| off [--unverified] [--json]` | Loads Xdebug into a PHP version or removes it; see [Xdebug](php.md#xdebug). |
| `okhre php default [<8.4> \| --clear] [--json]` | The PHP version `php` runs outside projects (`[php] default` in `etc\app.toml`); without either, shows it. Removing that version clears it. |

## Other tools

| Command | Does |
| --- | --- |
| `okhre nginx list \| available \| install [--file <zip>] \| update \| rollback \| remove` | The same for nginx, from its GitHub releases; see [nginx](versions.md#nginx). |
| `okhre nginx use <slot> [--json]` | Chooses the nginx that serves every site (`[nginx] slot` in `etc\app.toml`) and restarts nginx from that version. |
| `okhre mysql list \| available \| install [--file <zip>] \| update \| rollback \| remove` | The same for MySQL; see [MySQL](mysql.md). Innovation lines and 8.0 get a warning. `remove --delete-data` asks you to type the version and also deletes the copies updates left. |
| `okhre db list \| create \| drop [--mysql 8.4] <name>` | A MySQL version's databases (the only installed one when `--mysql` is left out). Names use `a-z`, `0-9` and `_`. `drop` asks you to type the name. MySQL must be running. |
| `okhre db env <name> [--mysql 8.4]` | Prints how to connect to that database: host, port, database, user, password and URL. |
| `okhre db open <name> [--with heidisql\|dbeaver\|tableplus]` | Opens the database in HeidiSQL or DBeaver, connected; TablePlus only starts. |
| `okhre redis \| mailpit \| rustfs list \| available \| install [--file <zip>] \| update \| rollback \| remove` | The same for Redis (slots such as `8.12`), Mailpit and RustFS, from their GitHub releases; see [Redis, Mailpit and RustFS](services.md). |
| `okhre redis \| mailpit \| rustfs env [<slot>]` | Prints how to connect to it (host, port and URL; RustFS's endpoint, keys and region). Redis takes a slot when more than one is installed. |
| `okhre composer list \| available \| install [2\|2.2] [--file <phar>] \| update \| rollback \| remove` | The same for Composer; see [Composer](composer-and-terminals.md#composer). `--file` takes a `composer.phar` from getcomposer.org and the `.sig` next to it, else the one published for that version. |
| `okhre rescan [--json]` | Registers builds copied by hand into `bin\php\`, `bin\nginx\` or another tool's `bin` folder. |

## Terminals

| Command | Does |
| --- | --- |
| `okhre shim on \| off \| status [--json]` | Puts `<root>\bin\shim` first in your Path, takes it out, or says whether it is there and first; see [Composer and terminals](composer-and-terminals.md). |
| `okhre which php \| composer [--json]` | What `php` or `composer` runs in the current folder, and why. Works without the agent. |

## Window and setup

| Command | Does |
| --- | --- |
| `okhre gui` | Opens the window, or brings the open one to the front. |
| `okhre gui reset` | Deletes the window's settings (`%APPDATA%\Okhre Stack\gui.toml`); the window opens with the defaults. Works without the agent. |
| `okhre protect-folder <folder>` | Lets only you, administrators and Windows change a folder and what it holds; see [With the zip](install.md#with-the-zip). |
| `okhre uninstall [--yes] [--root DIR]` | Takes back what Okhre put outside its root folder, then stops the agent; see [Removing Okhre](removing.md). With `--root`, an agent of another folder keeps running. Works without the agent. |
