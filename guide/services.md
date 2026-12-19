# Redis, Mailpit and RustFS

```powershell
okhre redis install        # without a version: the newest
okhre mailpit install
okhre rustfs install
okhre service on redis     # start it now and with the agent; off stops it for good
okhre redis env            # host, port, password and URL (also mailpit, rustfs)
```

Each comes from its project's GitHub releases (`redis-windows/redis-windows`,
`axllent/mailpit`, `rustfs/rustfs`) and is checked against the SHA-256 GitHub publishes
for the file. A release without one is not offered.

## Redis

Okhre uses the Cygwin build of Redis. Each `major.minor` is a slot with its own port
(15379 for the first) and data folder, `data\redis\8.12\`.

`etc\redis\8.12\redis.conf` is written once and is yours. redis-server runs on
`00-okhre.conf`, rewritten at every start with the port, `bind 127.0.0.1` and the data
folder, which includes `redis.conf` first, so those keys win. Paths in either file are
Cygwin paths: `/cygdrive/d/folder` for `D:\folder`.

Laravel needs `REDIS_CLIENT=predis` unless PHP has the `redis` extension.

## Mailpit

Mailpit catches every mail sent to SMTP port 11025, so none leaves your PC. Read them in
its web UI at `http://127.0.0.1:18025`. Mails are kept in `data\mailpit\mailpit.db`.

## RustFS

RustFS answers S3 calls on port 15090, with its console at
`http://127.0.0.1:15091/rustfs/console/`. Files are kept in `data\rustfs\`. The key and
secret are `rustfsadmin` / `rustfsadmin`. `okhre rustfs env` gives the endpoint, keys and
region, with path-style addressing on. It creates no bucket: create one in the console.

## Running them

One Mailpit and one RustFS run at a time: the highest installed version, or `slot` in
`[mailpit]` or `[rustfs]` in `etc\app.toml`, where their ports can be changed too.

`okhre service on <name>` starts a service now and every time the agent starts, by
setting `run` in `etc\app.toml`; `off` stops it and keeps it stopped. It works for
`mysql-8.4`, `redis-8.12`, `mailpit`, `rustfs` and `php84` (a PHP version kept running
with no site); `mysql` or `redis` alone is enough when one version is installed.

On the Services page of the window, each of these has its switch, its ports and a … menu:

- *Connection details* shows what `okhre <tool> env` prints, each value with its own
  *Copy*.
- *Open the web UI* for Mailpit, and *Open the console* for RustFS.
- *Databases* for MySQL; see [MySQL](mysql.md#databases).

![The Services page](images/services.png)

Removing Redis, Mailpit or RustFS keeps its data, unless you choose to delete it and type
its name.
