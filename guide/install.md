# Installing and updating Okhre Stack

## Requirements

- Windows 10 or 11, 64-bit. Okhre's own programs need nothing else.
- The Visual C++ Redistributable (x64), which PHP needs. When it is missing, `okhre doctor`,
  the error and the window's *Open the download page* lead to
  [Microsoft's page](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist).

## With the installer

Download `okhre-stack-<version>-setup.exe` from the
[Releases page](https://github.com/ItsGaiJ/okhre-stack/releases) and run it. It speaks
English and French.

- It installs for your Windows user only.
- It suggests `C:\Okhre`. Another folder must be empty or hold an earlier Okhre, and its
  path may have only letters A–Z, digits, spaces and punctuation (see
  [The folder's path](#the-folders-path)).
- Only you, administrators and Windows can change a folder it creates.
- It adds *Okhre Stack* to the Start menu, and to the desktop if you tick that box.
- It adds Okhre to Windows' *Installed apps*, where you can remove it (see
  [Removing Okhre](removing.md)).

To install without any window, for example from a script:

```powershell
.\okhre-stack-<version>-setup.exe /VERYSILENT /DIR="D:\Okhre"
```

## With the zip

`okhre-stack-<version>-x64.zip` holds one folder, `Okhre`, with the five programs, the
licences and a short `README.txt`. Unpack it where you like and open `okhre-gui.exe`.

On a PC with other Windows accounts, every account can change a folder made at the top of
a drive, such as `C:\Okhre`. To keep it to you, administrators and Windows, as the
installer does, run this in that folder:

```powershell
.\okhre protect-folder .
```

## Checking the download

The release page also has `SHA256SUMS.txt`, with one line per file. To check a file:

```powershell
Get-FileHash .\okhre-stack-<version>-setup.exe
```

The hash it prints must match that file's line in `SHA256SUMS.txt` (upper or lower case
does not matter).

Each file also has a build attestation, which says it was built by this repository's
release workflow from the tagged commit. With the [GitHub CLI](https://cli.github.com):

```powershell
gh attestation verify .\okhre-stack-<version>-setup.exe --repo ItsGaiJ/okhre-stack
```

## If Windows warns you

Windows marks the files you download from the internet. Microsoft Defender SmartScreen
may then stop a marked program it does not recognise yet, such as a new release, with
*Windows protected your PC*. Once you have checked the download:

- **The installer:** click *More info*, then *Run anyway*. If *Run anyway* does not appear,
  right-click the file, choose *Properties*, tick *Unblock*, click *OK* and run it again.
- **The zip:** unblock the zip the same way *before* unpacking it, so the programs inside
  are not marked either. If you have already unpacked it, run this in the `Okhre` folder:

  ```powershell
  Get-ChildItem -Recurse | Unblock-File
  ```

Unblocking changes only the files you choose, and only that mark.

**Smart App Control.** Some Windows 11 PCs have Smart App Control on, which blocks
programs that are not code-signed and offers no *Run anyway*. Okhre's programs are not
code-signed yet, so they cannot run on such a PC, and unblocking does not change that.

## The folder's path

MySQL, PHP and nginx cannot read a path with characters other than A–Z, digits, spaces and
punctuation, such as an accent. The installer refuses such a folder, and the agent will
not start in one (`root_path_not_ascii`); `okhre agent start` checks it first. Choose a
folder such as `C:\Okhre`.

## Updating Okhre

Settings › About › *Check for updates*, or `okhre update`, asks GitHub for the newest
release and compares it with yours. When a newer one is out, *What's new* opens its
release page, where the installer and the zip are. Okhre asks only when you click or run
it, and does not download or install anything by itself.

Run the newer installer. It finds the earlier install, closes the window, stops the agent
and its services, replaces the programs, then starts again what was running. Your
settings, installed versions, databases, certificates and logs stay as they are.

With the zip: quit the window (*Quit* in the tray icon's menu), stop the agent
(`okhre agent stop`), replace the five programs, and start the window again.

## The programs

| Program | What it is |
| --- | --- |
| `okhre-gui.exe` | The window, and the icon in the notification area. |
| `okhre.exe` | The command line. |
| `okhre-agent.exe` | The agent, which runs the services. |
| `okhre-helper.exe` | Writes Okhre's domains into the hosts file. It runs with admin rights, and only when you ask (`okhre hosts sync`, *Update hosts*). |
| `okhre-shim.exe` | Copied as `php.exe` and `composer.exe` into `bin\shim`, for [terminals](composer-and-terminals.md). |

Next: [add your first site](sites.md).
