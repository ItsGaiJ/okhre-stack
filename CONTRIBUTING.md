# Contributing to Okhre Stack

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

Tests marked `#[ignore]` start programs or need an agent, so `cargo test` leaves them
out. CI runs the ones that need neither a running agent nor a download:

```powershell
cargo test -p okhre-platform --lib -- --ignored
cargo build -p okhre-agent --example fake_mailpit
cargo test -p okhre-agent --test services -- --ignored
```

The services test starts its own agent on a temporary root with a fake Mailpit, so no
other agent may be running.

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
