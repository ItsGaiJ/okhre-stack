# Removing Okhre

## Installed with the installer

Remove *Okhre Stack* from Windows' *Installed apps*. The uninstaller:

1. closes the window;
2. runs `okhre uninstall --yes`, which takes back what Okhre put outside its folder and
   stops the agent (see below);
3. removes the programs and the shortcuts.

When something could not be taken back, for example because you refused a Windows prompt,
it asks whether to remove the programs anyway. If you keep them, run the uninstaller again
later to take back the rest.

At the end, one box, unticked, offers to delete the settings, the installed versions and
the databases in the root folder as well. Leave it unticked to keep them for a later
install. A silent uninstall (`unins000.exe /VERYSILENT`) never deletes them.

## From the window or a terminal

```powershell
okhre uninstall
```

Settings › Advanced › *Remove Okhre from Windows* in the window does the same: it shows
the same list and asks first, and the window closes at the end.

`okhre uninstall` takes back what Okhre put outside its root folder, in this order:

1. its entry in your Path (`okhre shim on`);
2. the *Start with Windows* value;
3. the hosts file's block (Windows asks for admin rights);
4. every CA Okhre made in your certificate store (Windows asks you to confirm each);
5. the window's settings;
6. then it stops the agent and its services.

It lists only what is there and asks once; `--yes` skips that question, never Windows'
own. What you refuse stays, and is named at the end with the command that takes it back;
the exit code is then 1, and running it again does only what is left.

It leaves what this folder did not write: a *Start with Windows* value that starts another
folder's window, another root's entry in your Path, and a CA Okhre did not make, such as
mkcert's. It names the projects whose folder holds a `.okhre.toml`; those files belong to
the projects and stay.

It deletes nothing in the root folder. Delete the folder yourself afterwards; the
databases are in `<root>\data`.
