# Contributing to Okhre Stack

Thank you for helping. Bug reports, ideas, translations and code are all welcome.

## Issues

- **A bug:** open a [bug report](https://github.com/ItsGaiJ/okhre-stack/issues/new/choose).
  The output of `okhre doctor` and the Okhre version help most.
- **An idea:** open a feature request, saying what you are trying to do; the best way to
  do it can come later.
- **A security problem:** do not open an issue; see [SECURITY.md](SECURITY.md).

## Pull requests

- For anything larger than a small fix, open an issue first, so the change is agreed
  before you spend time on it.
- One change per pull request. CI must pass: the checks are listed under
  [Building and checking](#building-and-checking).
- A new dependency, or a change to the agent's messages, the root folder's layout or the
  ports, is discussed in an issue first.
- Commit messages are one line that names the change, with a prefix: `feat:`, `fix:`,
  `docs:`, `refactor:`, `build:` or `ci:`.
- Your contribution is published under the
  [GNU General Public License, version 3 or later](LICENSE), like the rest of the project.

## Rules the code keeps

These keep Okhre contained and safe to run beside anything else on the PC:

- No Windows services, and no admin rights, except `okhre-helper.exe` for the hosts file,
  started elevated by `okhre` or the window (never the agent), only when the user asks.
- The agent's children run inside a job object that ends them when the agent ends.
- Services bind `127.0.0.1` only, and never use ports 49152 to 65535.
- Okhre writes only inside its root folder, except the places listed in
  [Removing Okhre](guide/removing.md). It never edits a project's `.env` or any other file
  in a project folder, except `.okhre.toml` when the user creates it.
- The app never asks users to remove or change other software. When something else is in
  the way, it says so and offers a way limited to Okhre.
- Downloads come only from the hosts in `crates/agent/src/download.rs`, over HTTPS, and
  are checked (SHA-256, or a signature for MySQL and Composer) before anything is
  unpacked. No zip entry is unpacked outside its folder.
- The agent sends snake_case codes with parameters, never sentences; the window and
  `okhre` turn them into text.
- Every string in `crates/gui/ui` is wrapped in `@tr(…)`, with its French translation.
- `unsafe` only in `crates/platform`, each block with a `// SAFETY:` comment.
- `thiserror` in libraries, `anyhow` in programs, `tracing` for logs, and no `unwrap()`
  outside tests.
- Every source file starts with `// SPDX-License-Identifier: GPL-3.0-or-later`.

## Building and checking

Okhre Stack is written in Rust. [rustup](https://rustup.rs) installs the toolchain named in
`rust-toolchain.toml` on the first build.

```powershell
cargo build --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo fmt
cargo deny check
```

CI runs the same checks on every push and pull request.

## Code layout

| Crate | Role |
| --- | --- |
| `agent` | `okhre-agent.exe`: owns every process and all state, and serves the pipe. |
| `cli` | `okhre.exe`, a thin client. |
| `gui` | `okhre-gui.exe`, the Slint window; a thin client. |
| `proto` | The messages shared by the agent and its clients. |
| `core` | Settings, ports, templates and the state machine; no Windows code. |
| `platform` | All Win32 code: job object, pipe security, process launch, folder rights. |
| `helper` | `okhre-helper.exe`, the only program that runs with admin rights; it rewrites the hosts file's block and nothing else. |
| `shim` | `okhre-shim.exe`, copied as `php.exe` and `composer.exe` into `bin\shim`. |

The window and `okhre` talk to the agent over the named pipe
`\\.\pipe\okhre-agent-<user SID>`, in newline-delimited JSON.

Every program is built with its C runtime linked in (`.cargo/config.toml`) and carries the
icon and version information from `assets/` (`crates/windows-resource.rs`); CI checks that
none imports the runtime. `assets/logo.svg` is the logo. `assets/okhre.ico` holds the tile
from 16 to 256 px: `icon-16.svg` to `icon-32.svg` for the small sizes, `icon.svg` for the
others.

## Ignored tests

Tests marked `#[ignore]` start programs, need an agent or read the real servers, so
`cargo test` leaves them out. CI runs the ones that need neither a running agent nor a
download:

```powershell
cargo test -p okhre-platform --lib -- --ignored
cargo build -p okhre-agent --example fake_mailpit
cargo test -p okhre-agent --test services -- --ignored
```

The services test starts its own agent on a temporary root with a fake Mailpit, so no
other agent may be running.

The download sources are checked every night by `.github/workflows/sources.yml`: for
each tool, the newest version of each line must be on an allowed host, with its checksum
or signature, and answer. Only a file's first byte is asked for. To run it by hand:

```powershell
cargo test -p okhre-agent --bin okhre-agent sources:: -- --ignored
```

The pipe and measurement tests are run by hand. They need a running agent, with nginx and
PHP installed, that serves the fixture folder (`tests/fixtures/www`) as the project
`spike`:

```powershell
$env:OKHRE_ROOT = 'D:\okhre-dev'
cargo test -p okhre-agent --test pipe -- --ignored --test-threads 1
```

A debug build reads `OKHRE_TEST_NAME` (letters, digits and dashes): its agent, `okhre` and
window then add that name to their pipes and job object, so a test agent runs beside your
own. A release build ignores it.

## Translations

The window's translations live in `crates/gui/lang/<lang>/LC_MESSAGES/okhre-gui.po` and
are built into the program. Every string in `crates/gui/ui` is wrapped in `@tr(…)`. After
changing strings, list them with
[slint-tr-extractor](https://crates.io/crates/slint-tr-extractor)
(`cargo install slint-tr-extractor`) and update the `.po` files:

```powershell
slint-tr-extractor --no-default-translation-context crates/gui/ui/*.slint -o okhre-gui.pot
```

## MySQL's lines

`crates/core/src/provider/mysql.toml` lists MySQL's release lines and how long each gets
fixes. Update it when MySQL starts or ends a line; new patches need no change.

## Making a release

`.github/workflows/release.yml` builds a release:

1. A tag named after the workspace's version, such as `0.9.0`, starts it.
2. It runs fmt, clippy, the tests and `cargo deny check`, then builds the programs.
3. It writes `THIRD-PARTY-LICENSES.html` with
   [cargo-about](https://github.com/EmbarkStudios/cargo-about) (`about.toml`,
   `about.hbs`), adding the Inter font's licence.
4. It makes the zip, the installer (`installer/okhre.iss`, with
   [Inno Setup](https://jrsoftware.org/isinfo.php) 7) and `SHA256SUMS.txt`.
5. It opens a draft release with that version's notes from `CHANGELOG.md`.

*Run workflow* on the Actions tab does the same without a tag or a release: the files stay
on the run's page.

To build the installer locally, with Inno Setup 7 installed:

```powershell
ISCC -dAppVersion=0.9.0 -dSourceDir=<folder with the five programs, LICENSE.txt and THIRD-PARTY-LICENSES.html> installer\okhre.iss
```
