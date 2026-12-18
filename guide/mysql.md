# MySQL

```powershell
okhre mysql install 8.4    # without a version: the newest LTS line
okhre service on mysql-8.4 # start it now and with the agent
okhre db create shop
okhre db env shop          # host, port, database, user, password and URL
```

## Versions

Each MySQL line (`8.4`, `9.7`, `26.10`) is a slot with its own port (15306 for the first)
and data folder, `data\mysql\8.4\`, so several can run side by side. Okhre reads the
versions from the release tags of MySQL's GitHub repository (`mysql/mysql-server`), and
downloads each build and its GPG signature from `cdn.mysql.com`. Every build is checked
against that signature with MySQL's key, which is built into Okhre; a build that fails the
check is deleted and nothing is installed.

Okhre knows how long each line gets fixes. A line newer than the ones it knows is an
Innovation line. Installing an Innovation line or 8.0 shows a warning, and the window
marks each line *LTS* or *Innovation*.

When MySQL's servers refuse the download, download the zip from MySQL's site and install
it with `okhre mysql install --file mysql-8.4.11-winx64.zip`. It is checked against the
`.asc` saved next to it, else against the one the CDN serves for that version.

## Settings and first start

At the first start, Okhre writes `etc\mysql\8.4\my.ini` once; it is yours to edit. It
also writes `conf.d\00-okhre.cnf` at every start, with the port,
`bind-address = 127.0.0.1`, X Protocol off and the folders. MySQL runs on `00-okhre.cnf`,
which includes `my.ini` first, so Okhre's keys win.

Then Okhre sets up the data folder. `root` has no password and can connect over TCP
(`root@127.0.0.1`), as a project does. MySQL's own log is `logs\mysql-8.4-error.log`,
which `okhre logs mysql-8.4` follows.

## Databases

```powershell
okhre db list
okhre db create shop
okhre db env shop
okhre db open shop --with heidisql   # or dbeaver, tableplus
okhre db drop shop                   # asks you to type the name
```

Names use `a-z`, `0-9` and `_`. `--mysql 8.4` chooses the version when more than one is
installed. MySQL must be running.

`okhre db open` opens the database in HeidiSQL or DBeaver, connected. TablePlus cannot be
told which database to open, so it only starts.

In the window, MySQL's … menu on the Services page has *Databases*, to create and drop
databases, see each one's connection details, and open it in HeidiSQL, DBeaver or
TablePlus when installed.

Okhre never writes your project's `.env`: copy the connection details from `okhre db env`
or the window.

## Updates and rollback

An update first checks that the drive has room for a copy of the data (its size plus
10%). It stops MySQL, copies `data\mysql\8.4\` to `data\mysql\8.4.before-<version>\`, then
starts the new build, which upgrades the data; this can take minutes. When the new build
does not start, the copy is put back and the old build runs again. The data of the failed
start is kept in `8.4.failed-<version>\`.

`okhre mysql rollback 8.4` stops MySQL, puts the copy back and starts the previous build.
The data written since the update is kept in `8.4.after-<version>\`.

Okhre never deletes these folders on its own, except the `before-` copy once its rollback
is gone. `okhre mysql remove 8.4 --delete-data` deletes them all with the data, after you
type the version.
