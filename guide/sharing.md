# Sharing a project's setup

A project folder can hold a `.okhre.toml`, committed with the code, so that adding the
folder on another computer sets the site up the same way:

```toml
[project]
preset = "laravel"
docroot = "public"
php = "8.4"
services = ["mysql:8.4", "redis"]
domain = "shop.test"

[[process]]
name = "queue"
cmd = "php artisan queue:work"

[[schedule]]
cron = "* * * * *"
cmd = "php artisan schedule:run"
```

Every key is optional. An unknown key makes the file unusable, and the error names its
line and key; the site itself still works. `[[process]]` and `[[schedule]]` take the same
keys as in a [project file](processes-and-schedules.md).

## Adding a project that has one

`okhre project add` reads the file. `preset`, `docroot`, `php` and `domain` fill in what
the command line does not give (the domain only when no other site has it), once, when the
folder is added: later changes to them are not read. A PHP version or service from
`services` that is missing or off is listed with the command that installs it or turns
it on. Nothing is installed or turned on by itself.

In the window, the *Add site* form says it was filled in from the file, lists what the
file asks for that is missing, each with *Install* or *Turn on*, and shows its commands
with a switch, *Run these commands: I have read them*.

## Approving its commands

A shared file can run commands on your PC, so its processes and schedules run only once
you approve them. `okhre project approve <site>` prints them, then lets them run. In the
window, they wait greyed out under *Review*, which shows them with *Approve*.

The processes and schedules stay linked to the file, which is read again at every
`okhre reload` and every change to the site. When the file changes a process's `cmd`,
`cwd` or `env`, or a schedule's `cmd`, those commands stop and wait for approval again;
a new cron line, `autostart`, `restart` or name keeps the approval. The approval is kept
as `approved` in the project file: the SHA-256 of each approved command.

A process of the site's own with the same name replaces the shared one, and a schedule
identical to one of the site's own runs once. Shared commands are changed in the file, not
with `okhre project process` or `schedule`, whose lists show where each one comes from in
a FROM column. On the Commands page they carry a *Shared* mark and have no … menu.

## Writing one

`okhre init <site>` writes the site's `.okhre.toml` into its folder: its preset, web
root, PHP version, the services switched on, its first domain, its processes and its
schedules. It never writes a process's `env`, which can hold secrets, and says which
processes have one. `--print` shows the file without writing it, and an existing file is
replaced only with `--force`. The commands it writes count as approved.

In the window, *Share settings (.okhre.toml)* in the site's … menu on the Sites page shows
the file before writing it, and offers *Replace* when there is one already.
