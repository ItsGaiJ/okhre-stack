# Composer and terminals

## Composer

```powershell
okhre composer install       # slot 2: the newest 2.x
okhre composer install 2.2   # the LTS, for PHP older than 7.2.5
```

Composer comes from `getcomposer.org`. Each `composer.phar` is checked against the
SHA-256 published beside it, and against its `.sig`, signed by Composer's *Tags* key,
which is built into Okhre. It goes to `bin\composer\<version>\composer.phar`.

Okhre reads Composer's version with the newest installed PHP, so install a PHP version
first. Slot `2` follows every 2.x release, so its update can move to a new minor (2.11 to
2.12). `2.2` gets only critical security fixes, until 2026-12-31, and says so. Composer is
not a service: it runs only when you call it.

## A terminal for one site

*Open a terminal* in a site's … menu on the Sites page, or the terminal button by a site
on the Commands page, opens Windows PowerShell in the site's folder. In that window, and
only there, Okhre's `php` and `composer` come first, so `php artisan migrate` or
`composer install` run with the site's PHP. Nothing is saved, and the switch below does
not need to be on.

## `php` and `composer` in your terminals

```powershell
okhre shim on          # then open a new terminal
php -v                 # in a project's folder: that project's PHP
okhre which php        # which PHP, and why
okhre shim off
```

`okhre shim on`, or Settings › *Use Okhre's PHP in terminals* in the window, puts
`<root>\bin\shim` first in your own Path and tells Windows the environment changed.
Terminals opened after that find Okhre's `php.exe` and `composer.exe` there; terminals
already open keep their old Path. `okhre shim off` takes out that one entry and leaves the
rest of your Path as it was. Nothing else in the environment changes.

`php` looks for its version from the current folder up, nearest folder first:

1. a site at that folder (its `php`);
2. the `[project] php` of a `.okhre.toml`;
3. a `.php-version` file (its first line: `8.4`, or `8.4.28` for 8.4).

Outside them it runs the default version: `okhre php default 8.4`, or *PHP outside
sites* in the window's Settings; else the newest installed. It runs with the version's
`php.ini` and `conf.d`, as the sites do.

`composer` runs the same way on that PHP, with the slot set by `[composer] default` in
`etc\app.toml` (slot `2` when not set), or the other installed slot when that one needs a
newer PHP. Arguments, input, output, Ctrl+C and the exit code pass through. The shim adds
about 15 ms to `php -v` and 40 ms to `composer --version`.

A site's processes and schedules find the shim first in their Path too, whether or not it
is on.

## With another PHP on your PC

Windows reads the machine's Path before yours, so a `php` or `composer` listed there is
still found first. Okhre leaves it in place: `okhre shim status` and the window's Settings
name it. Your sites, processes and schedules use Okhre's PHP all the same.

To use Okhre's `php` and `composer` in one terminal only, with the shim on or off and
nothing saved:

```powershell
$env:Path = 'C:\Okhre\bin\shim;' + $env:Path
```

In a Command Prompt: `set "PATH=C:\Okhre\bin\shim;%PATH%"`.
