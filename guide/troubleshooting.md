# When something goes wrong

## okhre doctor

```powershell
okhre doctor
```

It checks what usually goes wrong on a PC, one line per check, and changes nothing:

- every installed PHP starts (it needs the Visual C++ runtime);
- which other program holds port 80, 443 or one of Okhre's ports;
- the hosts file;
- Okhre's CA: whether Windows trusts it, and the days it has left;
- the port ranges Windows keeps for its own use;
- free space on the root folder's drive;
- the shim in your Path;
- how to exclude the root folder from Microsoft Defender, which it cannot read without
  admin rights.

Each line is `ok`, `info`, `warning` or `problem`, and the exit code is 1 when any is a
problem.

## A service does not run

`okhre status` lists every service with its state (`running, busy` for a PHP process
serving a request), process id, port, restarts and uptime. Then come the requests waiting
for a PHP process, and what keeps a service from running or from its port.

- A service that stops on its own is started again, with a growing pause between tries.
- A service counts as running only while the process Okhre started is the one listening
  on its port.
- When a PHP process's port is busy, Okhre takes another one.
- When another program holds a service's port, `okhre status` and the window name it.
  For nginx on ports 80 and 443, see [Domains and HTTPS](domains-and-https.md#ports-80-and-443).
- `okhre logs <service>` shows the last lines of its log, each with its date and time;
  `-f` keeps following. nginx's log includes its `error.log` and `access.log` lines. The
  Logs page in the window does the same, and the files are in `logs\`.

![The Logs page following nginx](images/logs.png)

## The agent does not start

`okhre agent start` and the window's *Start agent* say why. For a mistake in
`etc\app.toml`, they name the file, the line and the key; a mistake in a project file
makes only that site invalid, and `okhre project list` says why. The agent also refuses a
root folder whose path it cannot read; see [The folder's path](install.md#the-folders-path).

When an agent of another Okhre version runs, `okhre agent stop` stops it, and the window
offers *Restart the agent*.

## Other things to know

- *Windows protected your PC* when opening the installer or a program from the zip: see
  [If Windows warns you](install.md#if-windows-warns-you).
- When the agent stops, every service it started stops with it.
- `php` in a terminal runs another PHP: a `php` in the machine's Path comes first. See
  [With another PHP on your PC](composer-and-terminals.md#with-another-php-on-your-pc).
- `curl` fails on an Okhre site over HTTPS: use `curl --ssl-no-revoke`; see
  [HTTPS](domains-and-https.md#https).
- PHP does not start: install the
  [Visual C++ Redistributable (x64)](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist).

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success. |
| 1 | An error the agent reported, or a check or step that failed. |
| 2 | The agent is not running, or its pipe belongs to another Windows user. |
| 3 | A mistake in the command line. |
