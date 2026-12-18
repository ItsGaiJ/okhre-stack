# PHP versions and Xdebug

## Installing a version

```powershell
okhre php available        # what php.net offers, with each version's support state
okhre php install 8.4      # the newest 8.4 patch; or a patch such as 8.4.29
okhre php list             # what is installed
```

PHP comes from php.net (x64, non-thread-safe) and is checked against the SHA-256 php.net
publishes. php.net publishes none for old patches: those need `--unverified`. The
Versions page in the window does the same. Updates, rollbacks and builds you add by hand
are described in [Installing, updating and rolling back versions](versions.md).

## How sites use it

Each site names its PHP version, and a version runs only while an enabled site uses it.
In front of each version's `php-cgi` processes, Okhre hands each request to a free process,
and starts more while all are busy, up to `max`. Extra processes stop after being idle. A
PHP script that calls its own site does not hang as long as a process is free. New
settings or a new build apply after the current requests end, without dropping one.

`okhre php set` changes a version's processes in `etc\app.toml`, keeping its comments,
and applies them at once:

```powershell
okhre php set 8.4 --min 2 --max 8 --idle 300
okhre php set 8.4 --run       # keep 8.4 running with no site; --no-run undoes it
```

The keys are listed under [`[php."8.4"]`](root-folder.md#etcapptoml). In the window, a
version on the Versions page has *Change* for its processes, and *Allow without a site*,
which puts the version on the Services page with a switch that keeps it running.

## php.ini

Each version's `etc\php\8.4\php.ini` is made once, from its `php.ini-development`, with
curl, exif, fileinfo, gd, intl, mbstring, mysqli, openssl, pdo_mysql, pdo_sqlite, sodium,
sqlite3 and zip enabled when the build has them. After that it is yours, and Okhre never
rewrites it.

`conf.d\00-okhre.ini`, read after it and rewritten when needed, sets `extension_dir` and
the temporary, upload and session folders. To change one of these, add a file in that
`conf.d` that sorts after it, such as `90-mine.ini`.

## Xdebug

```powershell
okhre php xdebug 8.4 on --unverified
okhre php xdebug 8.4 off
```

The first `on` downloads the newest Xdebug php.net built for that version into
`bin\pecl\xdebug\`. php.net publishes no checksum for it, hence `--unverified`; the window
asks before that download. The version's processes restart with Xdebug once their current
request ends, and `off` unloads it and keeps the download for next time.

A request starts debugging with the `XDEBUG_TRIGGER` cookie, GET or POST value, while your
editor listens on 127.0.0.1:9003.

## PHP outside sites

The `php` command in your terminals follows each project's version; outside projects it
runs `okhre php default`. See [Composer and terminals](composer-and-terminals.md).
