<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo.svg" alt="" width="36" height="36">
  </picture>
  Okhre Stack
</h1>

[![Latest release](https://img.shields.io/github/v/release/ItsGaiJ/okhre-stack?sort=semver&label=release)](https://github.com/ItsGaiJ/okhre-stack/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/ItsGaiJ/okhre-stack/total)](https://github.com/ItsGaiJ/okhre-stack/releases)
[![CI](https://github.com/ItsGaiJ/okhre-stack/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ItsGaiJ/okhre-stack/actions/workflows/ci.yml)
[![Licence: GPL-3.0-or-later](https://img.shields.io/badge/licence-GPL--3.0--or--later-blue)](LICENSE)
[![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-blue)](#requirements)

A native local development environment for PHP on Windows. Okhre Stack runs nginx, PHP,
MySQL, Redis, Mailpit and RustFS for your projects, all from one folder.

A window for everyday work and the `okhre` command for scripts both drive a small agent
that starts, watches and stops the services.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="guide/images/overview-dark.png">
  <img src="guide/images/overview.png" alt="The Overview page of the Okhre Stack window" width="760">
</picture>

## Features

- **Sites in one step.** Add a project folder: Okhre recognises Laravel, Symfony,
  WordPress, plain PHP and static sites, picks the PHP version, and serves the site on
  `http://localhost:<port>` and on a `.test` domain.
- **HTTPS that browsers trust.** A local certificate authority signs a certificate for
  each site. Edge, Chrome and Firefox trust them once you allow it.
- **Every PHP version side by side.** Each site runs on its own version, served by a pool
  of PHP processes that grows while requests wait. Xdebug is one switch per version.
- **Databases and services.** MySQL (LTS and Innovation lines), Redis, Mailpit to catch
  outgoing mail, and RustFS for S3-compatible storage, with their connection details a
  click or a command away.
- **Composer and `php` in your terminals**, on each project's own PHP version.
- **Processes and schedules** per site: a queue worker, `npm run dev`, or
  `php artisan schedule:run` every minute.
- **A setup you can share.** A `.okhre.toml` committed with a project sets it up the same
  way on a teammate's PC. Its commands run only once they approve them.
- **Checked downloads.** PHP, nginx, MySQL and the rest come over HTTPS and are checked
  against their published SHA-256 or signature before anything is unpacked. Okhre asks
  first when a file has none.
- **Safe updates.** An update that does not start rolls back on its own, and MySQL's data
  is copied before each update.
- **Contained.** Everything lives in one folder, and every service listens on 127.0.0.1
  only, on Okhre's own ports. `okhre uninstall` takes back everything Okhre changed outside
  that folder.
- A window in English and French, in four styles, each light and dark.

## Requirements

- Windows 10 or 11, 64-bit.
- The [Visual C++ Redistributable (x64)](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist),
  which PHP needs. Okhre tells you when it is missing.

## Installation

Download the latest release from the
[Releases page](https://github.com/ItsGaiJ/okhre-stack/releases):

- **`okhre-stack-<version>-setup.exe`** installs Okhre for your Windows user, in
  `C:\Okhre` or a folder you choose, and adds it to the Start menu.
- **`okhre-stack-<version>-x64.zip`** holds the same programs, to unpack where you like.

`SHA256SUMS.txt` on the same page lists both files' checksums. If Windows SmartScreen
stops the download, see [If Windows warns you](guide/install.md#if-windows-warns-you).
See [Installing Okhre Stack](guide/install.md) for the details.

## Quick start

Open **Okhre Stack** from the Start menu, choose a language and a style, and start the
agent. On the **Versions** page, install nginx and a PHP version. Then, on **Sites**, choose
**Add site** and pick your project's folder.

The same from a terminal:

```powershell
cd C:\Okhre
.\okhre agent start
.\okhre nginx install
.\okhre php install 8.4
.\okhre project add D:\work\shop    # prints the site's addresses
```

To reach it as `https://shop.test`, see [Domains and HTTPS](guide/domains-and-https.md).

## Documentation

The [user guide](guide/README.md) covers:

- [Installing and updating Okhre Stack](guide/install.md)
- [The root folder and its settings](guide/root-folder.md)
- [Sites](guide/sites.md) and [domains with HTTPS](guide/domains-and-https.md)
- [PHP versions and Xdebug](guide/php.md)
- [MySQL](guide/mysql.md), and [Redis, Mailpit and RustFS](guide/services.md)
- [Installing, updating and rolling back versions](guide/versions.md)
- [Processes and schedules](guide/processes-and-schedules.md)
- [Composer and terminals](guide/composer-and-terminals.md)
- [Sharing a project's setup](guide/sharing.md)
- [The window](guide/window.md)
- [When something goes wrong](guide/troubleshooting.md)
- [Removing Okhre](guide/removing.md)
- [Command reference](guide/commands.md)

The guide is also in French: [Guide en français](guide/fr/README.md).

## Building from source

Okhre Stack is written in Rust, with a [Slint](https://slint.dev) window. With
[Rust](https://rustup.rs) installed, which picks the toolchain in `rust-toolchain.toml`:

```powershell
cargo build --workspace --release
```

The five programs are then in `target\release`. [CONTRIBUTING.md](CONTRIBUTING.md) covers
the tests, the translations and how a release is made.

## Privacy and security

Okhre Stack has no telemetry and goes online only when you ask it to; see
[PRIVACY.md](PRIVACY.md). To report a vulnerability, see [SECURITY.md](SECURITY.md). How
releases are built and who approves their signing: [Code signing policy](CODE_SIGNING.md).

## Licence

Copyright © 2026 ItsGaiJ. Okhre Stack is free software under the
[GNU General Public License, version 3 or later](LICENSE).

The window uses the [Inter](https://github.com/rsms/inter) font, © The Inter Project
Authors, under the SIL Open Font License 1.1
([crates/gui/fonts/OFL.txt](crates/gui/fonts/OFL.txt)).
