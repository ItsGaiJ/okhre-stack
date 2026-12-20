# Changelog

## 0.9.2

The user guide in French, and a fix for the window in French. What Okhre does, and does
not do yet, is unchanged: see
[0.9.0](https://github.com/ItsGaiJ/okhre-stack/releases/tag/0.9.0).

### Fixed

- In French, the Commands page scrolled sideways at the window's default size. *Run now*
  now reads *Lancer*, a schedule's last run *lancée à …*, and a long command is shortened
  with … before the row scrolls.

### Documentation

- The user guide is also in French:
  [Guide en français](https://github.com/ItsGaiJ/okhre-stack/blob/main/guide/fr/README.md).
  With the window in French, *?* opens it.

### Checking the download

`SHA256SUMS.txt` lists both files' SHA-256
([how to check](https://github.com/ItsGaiJ/okhre-stack/blob/main/guide/install.md#checking-the-download)),
and `gh attestation verify <file> --repo ItsGaiJ/okhre-stack` confirms a file was built by
this repository's release workflow.

## 0.9.1

A fix for the 0.9.0 beta. What Okhre does, and does not do yet, is unchanged: see
[0.9.0](https://github.com/ItsGaiJ/okhre-stack/releases/tag/0.9.0).

### Fixed

- On a Windows profile with no `Run` key yet, *Start with Windows* could not be read or
  turned on, and `okhre uninstall` stopped with *cannot read the Run key*. A missing key
  now means autostart is off, and turning autostart on creates it.

### Documentation

- The install guide says that Smart App Control blocks programs that are not code-signed,
  which Okhre's are not yet:
  [If Windows warns you](https://github.com/ItsGaiJ/okhre-stack/blob/main/guide/install.md#if-windows-warns-you).

### Checking the download

`SHA256SUMS.txt` lists both files' SHA-256
([how to check](https://github.com/ItsGaiJ/okhre-stack/blob/main/guide/install.md#checking-the-download)),
and `gh attestation verify <file> --repo ItsGaiJ/okhre-stack` confirms a file was built by
this repository's release workflow.

## 0.9.0

The first public release of Okhre Stack, a beta for Windows 10 and 11 (64-bit).

### What it does

- Runs nginx, PHP, MySQL, Redis, Mailpit and RustFS for your projects, all from one
  folder, through a window and the `okhre` command.
- Serves each project folder you add on `http://localhost:<port>` and on a `.test`
  domain, with HTTPS from a local certificate authority once you trust it. Laravel,
  Symfony, WordPress, plain PHP and static sites are recognised.
- Runs several PHP versions side by side, one per site, each served by a pool of
  processes. Xdebug is one switch per version.
- Offers MySQL's LTS and Innovation lines, Redis, Mailpit and RustFS, with their
  connection details in the window and from `okhre`.
- Puts `php` and `composer` on each project's PHP version in your terminals, and opens a
  terminal for one site from the window.
- Runs processes, such as a queue worker or `npm run dev`, and schedules per site.
- Shares a project's setup through a committed `.okhre.toml`, whose commands run only
  once you approve them.
- Downloads from the publishers' own hosts over HTTPS, and checks each file against its
  published SHA-256 or signature before unpacking it.
- Rolls back an update that does not start, and copies MySQL's data before each update.
- Installs for your Windows user with Setup, or from a zip. `okhre uninstall` takes back
  everything Okhre changed outside its folder.
- Shows the window in English or French, in four styles, light or dark, with a short tour
  on the first start.
- Says when a newer Okhre is out when you choose *Check for updates* in Settings › About,
  and asks no server otherwise.

### Not yet

- Okhre does not update itself: *Check for updates* links to the new release, whose
  installer goes over the old one.
- The programs are not code-signed yet, so Windows SmartScreen may stop the first
  download: see
  [If Windows warns you](https://github.com/ItsGaiJ/okhre-stack/blob/main/guide/install.md#if-windows-warns-you).
- The guide is in English only.
- Apache, MariaDB and PostgreSQL; database users per project; importing and exporting
  databases.
- A terminal inside the window: *Open a terminal* opens Windows PowerShell in the site's
  folder.
- Windows on ARM, and installing through winget.

### Checking the download

`SHA256SUMS.txt` lists both files' SHA-256
([how to check](https://github.com/ItsGaiJ/okhre-stack/blob/main/guide/install.md#checking-the-download)).
Each file also has a build attestation: with the GitHub CLI,
`gh attestation verify <file> --repo ItsGaiJ/okhre-stack` confirms it was built by this
repository's release workflow.
