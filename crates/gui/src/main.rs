// SPDX-License-Identifier: GPL-3.0-or-later

// No console window; output still reaches a parent terminal via attach_parent_console().
#![windows_subsystem = "windows"]

mod backend;
mod state;
mod view;

// Slint-generated code calls unwrap() internally.
#[allow(clippy::unwrap_used)]
mod ui {
    slint::include_modules!();
}

use slint::ComponentHandle;
use tokio::sync::mpsc::UnboundedSender;

use crate::backend::{Action, UiCommand};
use crate::ui::AppWindow;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Short commit id, set by build.rs; empty outside a git checkout.
const BUILD: &str = env!("OCHRE_BUILD");

/// Bundled translations, in the order of the language switch in Settings.
const LANGUAGES: [&str; 2] = ["en", "fr"];

fn main() -> anyhow::Result<()> {
    ochre_platform::console::attach_parent_console();

    if std::env::args()
        .skip(1)
        .any(|a| a == "--version" || a == "-V")
    {
        // Not println!: a shell that does not wait for GUI apps may have closed
        // the pipe already, and println! panics on a failed write.
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "ochre-gui {VERSION} {BUILD}");
        return Ok(());
    }

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    // The software renderer idles at half the memory of the OpenGL one with
    // the same look. SLINT_BACKEND still overrides it, for comparisons.
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new()
            .backend_name("winit".to_owned())
            .renderer_name("software".to_owned())
            .select()?;
    }

    let window = AppWindow::new()?;
    window.set_app_version(VERSION.into());
    window.set_build(BUILD.into());
    // English until the user picks another language; saving the choice comes later.
    if let Err(err) = slint::select_bundled_translation(LANGUAGES[0]) {
        tracing::warn!("cannot select the English translation: {err}");
    }
    let commands = backend::spawn(view::Ui::new(&window))?;
    connect_callbacks(&window, &commands);
    // Closing the window ends the GUI only; the agent keeps its services running.
    window.run()?;
    Ok(())
}

fn connect_callbacks(window: &AppWindow, commands: &UnboundedSender<UiCommand>) {
    let send = |commands: &UnboundedSender<UiCommand>| {
        let commands = commands.clone();
        move |command: UiCommand| {
            // Fails only if the backend thread died; there is nothing to tell then.
            let _ = commands.send(command);
        }
    };

    let to_backend = send(commands);
    window.on_act(move |action, target| {
        let action = match action.as_str() {
            "start" => Action::Start,
            "stop" => Action::Stop,
            _ => Action::Restart,
        };
        to_backend(UiCommand::Act {
            action,
            target: target.into(),
        });
    });

    let to_backend = send(commands);
    window.on_select_log(move |service| to_backend(UiCommand::SelectLog(service.into())));

    let to_backend = send(commands);
    window.on_toggle_group(move |group| to_backend(UiCommand::ToggleGroup(group.into())));

    let to_backend = send(commands);
    window.on_start_agent(move || to_backend(UiCommand::StartAgent));

    window.on_language_selected(|index| {
        let language = usize::try_from(index)
            .ok()
            .and_then(|index| LANGUAGES.get(index))
            .copied()
            .unwrap_or(LANGUAGES[0]);
        if let Err(err) = slint::select_bundled_translation(language) {
            tracing::warn!("cannot select the {language} translation: {err}");
        }
    });
}
