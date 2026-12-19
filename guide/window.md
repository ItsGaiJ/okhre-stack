# The window

Open *Okhre Stack* from the Start menu, or run `okhre gui`. The window connects to the
running agent, or offers to start it. Each Windows user has one window: opening it again
brings the open one to the front.

## Pages

![The Overview page](images/overview.png)

| Page | What it holds |
| --- | --- |
| Overview | What runs, which sites answer, and what needs attention. |
| Sites | Add, edit, switch on and off, open and remove [sites](sites.md). |
| Commands | Each site's [processes and schedules](processes-and-schedules.md), and a [terminal](composer-and-terminals.md#a-terminal-for-one-site) in its folder. |
| Services | Switch services on and off and restart them, as a list or as cards, with a log panel. Connection details, MySQL's [databases](mysql.md#databases), and Mailpit's and RustFS's web pages. |
| Logs | Follows nginx, a PHP version's processes, or a site's processes and schedules, each line with its date, time and the process that wrote it. |
| Versions | Install, update, roll back and remove [versions](versions.md) of PHP, Composer, nginx, MySQL, Redis, Mailpit and RustFS. |
| Settings | The window's look, terminals, *Start with Windows* and advanced options. |

A notice at the top of a page shows what concerns that page, the most important first: on
Sites, the hosts file out of date (*Update hosts*) or Okhre's CA not trusted (*Trust*); on
Services, a blocked service, or a setting that needs a restart (*Restart*); on Versions,
an update that rolled back. A service that cannot start because another program holds its
port names that program. A PHP version shows how many of its processes are busy and how
many requests wait.

The **?** at the right of each page's title says in a sentence what the page is for, and
*Read more in the guide* opens that page's topic of this guide in your browser.

On the first start, once you have chosen a style, a short tour points at each page in turn
with the same sentence, and ends by saying where to start; when the agent is not running,
that last card first offers *Start agent*. Enter or → goes on, ← goes back, and *Skip tour*
or Esc ends it. Settings › *Show the tour again* shows it once more.

## Styles

The first start asks for the language, already set to French when Windows is in French and
to English otherwise (also in Settings › General), and a style, one card per style with a
small preview:

- **Okhre**, soft cards (the default);
- **Flat**, rows straight on the window, without shadows;
- **Crisp**, small corners and thin edges;
- **Glass**, translucent panels over warm glows.

A click shows it on the whole window, and *Continue* keeps it. Settings › Appearance
changes it later, with the *Theme* (light, dark or the system's), the *Density*
(*Comfortable* gives rows, buttons and gaps more room than *Compact*; the text keeps its
size) and the *Navigation* (sidebar or top bar). A style changes only how the window
looks, never where things are. The window is in English and French.

## The tray icon

Closing the window hides it in the notification area; clicking the tray icon, or
`okhre gui`, shows it again. *Quit* in the icon's menu closes the window and the icon,
and leaves the agent and its services running.

Settings › *Start with Windows* (off by default) starts the icon at sign-in, with the
agent and without the window. It writes the "Okhre Stack" value of
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, and turning it off deletes the
value.

`okhre-gui.exe --tray` starts with the icon only, and starts the agent if it is not
running. `okhre-gui.exe --quit` closes the open window, as *Quit* does.

## Settings

![The Settings page](images/settings.png)

- *Use Okhre's PHP in terminals* and *PHP outside sites*: see
  [Composer and terminals](composer-and-terminals.md).
- Advanced › *Install from a file*: adds *Install from a file* next to *Back* in the list
  of versions on offer, with a file dialog opening in Downloads. When MySQL's servers
  refuse a download, the notice offers it with *Open the download page*, whatever the
  setting.
- Advanced › *Show maintenance actions*: adds *Rescan bin folder* to the Versions page
  (`okhre rescan`), and *Remove Okhre's domains* (`okhre hosts clear`) and *Stop trusting*
  (`okhre tls untrust`) to Settings. Each asks first.
- Advanced › *Remove Okhre from Windows*: see [Removing Okhre](removing.md).
- About: Okhre's version (and the agent's, when an older or newer one is still running),
  *Check for updates* (see [Updating Okhre](install.md#updating-okhre)), and *Guide*,
  which opens this guide's contents.

The window keeps its own settings (language, style, theme, density, navigation, list or
cards, advanced options) for each Windows user in `%APPDATA%\Okhre Stack\gui.toml`.
Settings › *Reset window settings*, or `okhre gui reset`, deletes that file and puts them
back to the defaults, so the window asks for a style again.

## The agent

When the agent is not running, the window offers *Start agent*. When it cannot start,
the window says why; for a mistake in `etc\app.toml`, with the file, the line and the key.
When an agent of another Okhre version runs, the window says so and offers *Restart the
agent*, which stops it and starts its own.
