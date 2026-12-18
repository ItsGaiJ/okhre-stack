Okhre Stack
===========

A local development environment for Windows: PHP, nginx, MySQL, Redis,
Mailpit and RustFS, run by one agent and a window. Everything listens on
127.0.0.1 only.

Start
-----
Open okhre-gui.exe, choose a style, then install what you need from the
Versions page.

This folder's path must have only letters A-Z, digits, spaces and
punctuation, such as C:\Okhre.

If you unpacked this folder from the zip and Windows says "Windows
protected your PC", click More info, then Run anyway. Or unblock the
programs, in PowerShell in this folder:

  Get-ChildItem -Recurse | Unblock-File

Where things go
---------------
Everything stays in this folder:

  okhre*.exe   the programs
  etc          your settings (app.toml, php.ini, my.ini...)
  bin          the installed versions of PHP, nginx, MySQL...
  data         the databases and the other services' data
  certs        the local certificate authority and the sites' certificates
  logs         the logs

Outside it, Okhre writes only what you turn on: your sites' names in the
hosts file (Windows asks for admin rights), its certificate authority for
HTTPS (Windows asks to confirm), its php and composer in your Path, and
Start with Windows. The window keeps its own settings in
%APPDATA%\Okhre Stack.

On a PC with other accounts, every account can change a folder made at the
top of a drive, such as C:\Okhre. To keep it to you, administrators and
Windows, run this in a terminal in this folder:

  .\okhre protect-folder .

The installer does it for the folder it creates.

Removing it
-----------
In the window: Settings > Advanced > Remove Okhre from Windows. Or in a
terminal in this folder: .\okhre uninstall. Both take back what Okhre put
outside this folder and stop the agent. Then delete the folder; the
databases are in data.

Licences
--------
Okhre Stack: LICENSE.txt (GNU General Public License, version 3 or later).
The projects it is built from: THIRD-PARTY-LICENSES.html.
Source and help: https://github.com/ItsGaiJ/okhre-stack
