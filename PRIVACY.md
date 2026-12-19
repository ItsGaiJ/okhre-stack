# Privacy

Okhre Stack has no account, no telemetry, no analytics and no crash reports. It sends
nothing about you, your PC or your projects anywhere.

## When Okhre goes online

Okhre connects to the internet only when you ask it to, from the window or with an `okhre`
command, and only over HTTPS to the hosts below. Nothing runs on a timer.

| When you | Okhre asks | For |
| --- | --- | --- |
| Install or update PHP, or turn on Xdebug | `downloads.php.net`, `www.php.net` | The list of versions, their support dates, the files and their SHA-256 |
| Install or update nginx, Redis, Mailpit or RustFS | `api.github.com`, `github.com`, `release-assets.githubusercontent.com` | The list of releases and the files |
| Install or update MySQL | `api.github.com`, `cdn.mysql.com` | The list of versions, the files and their signatures |
| Install or update Composer | `getcomposer.org` | The list of versions, the file, its SHA-256 and signature |
| Choose *Check for new versions* on the Versions page | The hosts above, for the tools you have installed | The lists of versions |
| Choose *Check for updates* in Settings › About, or run `okhre update` | `api.github.com` | The newest published Okhre Stack release |

Each request carries a user agent naming Okhre Stack, its version and this repository's
address. Like any web request, it also reaches the host with your IP address. What those
hosts log is up to them, under their own policies, such as
[php.net's](https://www.php.net/privacy.php),
[GitHub's](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement)
and [Oracle's](https://www.oracle.com/legal/privacy/) for MySQL.

Okhre never downloads from another host, and it follows a redirect only to one of these.

## What stays on your PC

- Everything Okhre installs and writes lives in its root folder: the tools, your
  databases, logs, certificates and settings.
- The window keeps its own settings (style, language, size) in
  `%APPDATA%\Okhre Stack\gui.toml`.
- Every service Okhre runs (nginx, PHP, MySQL, Redis, Mailpit, RustFS) listens on
  `127.0.0.1` only, so other computers on your network cannot reach it. Mail your projects
  send is caught by Mailpit and stays in the root folder.
- Okhre never reads or changes your project's `.env` file or other files in your project
  folders, except `.okhre.toml` when you choose to create it.

What Okhre changes outside its root folder, always at your request, is listed in
[Removing Okhre](guide/removing.md), and `okhre uninstall` takes it all back.

## Programs you run yourself

Composer, `npm`, your sites and the commands you add to a site's processes and schedules go
online the way they do on their own. Composer, for example, asks
[Packagist](https://packagist.org) for packages. Okhre starts them, but it does not watch,
change or send their traffic.

## Questions

Open an [issue](https://github.com/ItsGaiJ/okhre-stack/issues) for a question about this
page.
