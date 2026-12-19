# Security policy

## Supported versions

Only the newest release of Okhre Stack gets security fixes. Check yours in Settings ›
About, or with `okhre --version`.

## Reporting a vulnerability

Please do not open a public issue for a security problem. Report it privately on GitHub:
on the repository's **Security** tab, choose
[**Report a vulnerability**](https://github.com/ItsGaiJ/okhre-stack/security/advisories/new).

Include what you found, the steps to reproduce it, the Okhre version and your Windows
version. You will get an answer within seven days. Once a fix is released, the advisory
is published, crediting you unless you prefer otherwise.

## What counts

Okhre is built to keep a few promises. A way to break one of them is a vulnerability:

- Only `okhre-helper.exe` runs with admin rights, only when you ask, and it changes only
  the `# BEGIN okhre` block of the hosts file.
- The agent's named pipe accepts only your own Windows user.
- Every service listens on `127.0.0.1` only.
- Downloads come only from the listed hosts, over HTTPS, and are checked against their
  SHA-256 or signature before anything is unpacked. No file is unpacked outside its
  folder.
- Okhre writes only inside its root folder, except for the places listed in
  [Removing Okhre](guide/removing.md).
- The commands in a project's `.okhre.toml` run only after you approve them.

A flaw in PHP, nginx, MySQL, Redis, Mailpit, RustFS or Composer themselves belongs to
those projects. Please report it to them.
