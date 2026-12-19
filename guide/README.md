# Okhre Stack user guide

*[Français](fr/README.md)*

Okhre Stack runs nginx, PHP, MySQL, Redis, Mailpit and RustFS for your PHP projects on
Windows. Everything it installs and writes stays in one folder, the *root folder*
(`C:\Okhre` unless you chose another), and every service listens on 127.0.0.1 only.

Three programs work together:

- **The agent** (`okhre-agent.exe`) starts, watches and stops the services. One runs for
  each Windows user, and it takes every service down with it when it stops.
- **The window** (`okhre-gui.exe`, *Okhre Stack* in the Start menu).
- **The `okhre` command** (`okhre.exe`), which does everything the window does, and more.

The window and the command both talk to the agent, and either can start it.

## Running `okhre`

The examples in this guide write `okhre`. Run them in a terminal in the root folder:

```powershell
cd C:\Okhre
.\okhre status
```

To type `okhre` from any folder, add the root folder to your Path.

## Contents

1. [Installing and updating Okhre Stack](install.md)
2. [The root folder and its settings](root-folder.md)
3. [Sites](sites.md)
4. [Domains and HTTPS](domains-and-https.md)
5. [PHP versions and Xdebug](php.md)
6. [MySQL](mysql.md)
7. [Redis, Mailpit and RustFS](services.md)
8. [Installing, updating and rolling back versions](versions.md)
9. [Processes and schedules](processes-and-schedules.md)
10. [Composer and terminals](composer-and-terminals.md)
11. [Sharing a project's setup](sharing.md)
12. [The window](window.md)
13. [When something goes wrong](troubleshooting.md)
14. [Removing Okhre](removing.md)
15. [Command reference](commands.md)
