# Processes and schedules

## Processes

A site can run its own processes, such as a queue worker or `npm run dev`. Each one is a
service named `<site>/<name>`, kept in the [project file](sites.md#the-project-file):

```toml
[[process]]
name = "queue"
cmd = "php artisan queue:work"
autostart = true           # starts and stops with the site
restart = "on-failure"     # or "always", "never"
cwd = "frontend"           # optional, a folder inside the project
env = { QUEUE = "high" }   # optional
```

Or from a terminal:

```powershell
okhre project process add shop queue --cmd "php artisan queue:work" --autostart
```

`cmd` runs through `cmd.exe`, without a window, in the project folder (or `cwd`), with the
site's PHP version first on the Path. It counts as running after 2 seconds.

- `on-failure` restarts it after a pause when it exits with an error, and leaves it
  stopped when it exits with 0.
- `always` restarts it after any exit.
- `never` leaves it stopped.

Its exit code shows in `okhre status`, and its log is
`logs\projects\<site>\<name>.log`.

Stopping a process ends everything it started, such as `npm run dev` with its node and
esbuild. Windows has no gentle way to stop a program, so a queue worker stopped in the
middle of a job loses that attempt. Disabling or removing the site stops its processes,
and enabling it starts those with `autostart`.

## Schedules

A site can also run commands at set times, like cron. For Laravel, one line runs its
scheduler every minute:

```toml
[[schedule]]
cron = "* * * * *"
cmd  = "php artisan schedule:run"
```

Or: `okhre project schedule add shop "* * * * *" --cmd "php artisan schedule:run"`.

`cron` has five fields in this computer's local time: minute, hour, day of month, month
and day of week (0 or 7 is Sunday). Each is a number, a range (`1-5`), a step (`*/10`,
`0-30/5`), a list (`1,15`) or `*`; names (`mon`) and `@daily` are not read. When both day
fields are set, either one matching is enough, as in cron.

The agent checks the lines of every enabled site at the start of each minute, and runs
the due ones like a process that is not restarted: through `cmd.exe` in the project
folder, with the site's PHP version first on the Path.

- A run still going when its line is due again is skipped, with a `schedule_skipped`
  line in the log.
- Runs missed while the agent was off or the computer slept are not caught up.
- When the clocks go back an hour, a line due in the repeated hour runs once. When they
  go forward, a line due in the skipped hour does not run that day.

Each run writes a start line, its output, and its exit code with how long it took to
`logs\projects\<site>\schedule.log`, which `okhre logs <site>/schedule` follows; so a
process cannot be named `schedule`. Commands a run leaves running in the background keep
running until they end. The last run of each line shows in `okhre project schedule list`
and in the window, until the agent restarts. `okhre project schedule run shop 1` runs
line 1 now, due or not.

## In the window

![The Commands page](images/commands.png)

The Commands page lists each site's processes with their state (and exit code),
*Restart*, their log and an on/off switch; their … menu has *Edit* and *Remove*. A site
folds to one line that says how many of its processes run. In a narrow window the page
scrolls sideways (Shift + wheel, or the bar at the bottom).

*Add a process*, at the top of the page, by a site, or in the site's … menu on the Sites
page, asks for the name, the command, the folder, when to restart it, and whether it
starts with the site.

A site's schedules are listed under its processes: what the line means (*Every minute*,
*Every day at 02:30*, *Custom*), the last run (its dot red when it failed), the line and
the command, *Run now*, the log, and a … menu with *Edit* and *Remove*. *Add a schedule*
asks when (every minute, every hour at a minute, every day at a time, every week on a day
at a time, or a custom cron line) and the command.

The Sites page shows how many of a site's processes run and how many schedules it has.
The overview counts them, and a failing one shows under *Need attention*. Processes are
not services, so the Services page does not list them; the Logs page follows them
together or one at a time, and the schedule log under *Schedules*.

Processes and schedules from a project's `.okhre.toml` run only once you approve them;
see [Sharing a project's setup](sharing.md).
