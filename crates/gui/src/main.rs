// SPDX-License-Identifier: GPL-3.0-or-later

// No console window; output still reaches a parent terminal via attach_parent_console().
#![windows_subsystem = "windows"]

mod backend;
mod settings;
mod state;
mod view;

// Slint-generated code calls unwrap() internally.
#[allow(clippy::unwrap_used)]
mod ui {
    slint::include_modules!();
}

use std::cell::RefCell;
use std::rc::Rc;

use slint::ComponentHandle;
use tokio::sync::mpsc::UnboundedSender;

use crate::backend::{Action, UiCommand};
use crate::settings::Settings;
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

    slint::BackendSelector::new()
        .backend_name("winit".to_owned())
        .renderer_name("software".to_owned())
        .select()?;

    let window = AppWindow::new()?;
    window.set_app_version(VERSION.into());
    window.set_build(BUILD.into());
    let settings_path = settings::path();
    let saved = settings_path
        .as_deref()
        .map(settings::load)
        .unwrap_or_default();
    apply_settings(&window, &saved);
    let settings_file = keep_settings(&window, settings_path, saved);
    let commands = backend::spawn(view::Ui::new(&window))?;
    connect_callbacks(&window, &commands);
    // Closing the window ends the GUI only; the agent keeps its services running.
    window.run()?;
    if let Some(file) = settings_file {
        file.save_if_changed(&window);
    }
    Ok(())
}

fn apply_settings(window: &AppWindow, settings: &Settings) {
    use crate::settings::{Appearance, Navigation, ServicesView};
    let index = LANGUAGES
        .iter()
        .position(|code| *code == settings.language)
        .unwrap_or(0);
    if let Err(err) = slint::select_bundled_translation(LANGUAGES[index]) {
        tracing::warn!("cannot select the {} translation: {err}", LANGUAGES[index]);
    }
    window.set_language(i32::try_from(index).unwrap_or(0));
    window
        .global::<ui::Theme>()
        .set_appearance(match settings.appearance {
            Appearance::System => ui::Appearance::System,
            Appearance::Light => ui::Appearance::Light,
            Appearance::Dark => ui::Appearance::Dark,
        });
    window.set_navigation(match settings.navigation {
        Navigation::Sidebar => 0,
        Navigation::TopBar => 1,
    });
    window.set_view(match settings.services_view {
        ServicesView::List => 0,
        ServicesView::Cards => 1,
    });
    window.set_advanced(settings.advanced);
    window.set_rail_wanted(settings.sidebar_collapsed);
}

fn read_settings(window: &AppWindow) -> Settings {
    use crate::settings::{Appearance, Navigation, ServicesView};
    let language = usize::try_from(window.get_language())
        .ok()
        .and_then(|index| LANGUAGES.get(index))
        .copied()
        .unwrap_or(LANGUAGES[0]);
    Settings {
        language: language.to_owned(),
        appearance: match window.global::<ui::Theme>().get_appearance() {
            ui::Appearance::System => Appearance::System,
            ui::Appearance::Light => Appearance::Light,
            ui::Appearance::Dark => Appearance::Dark,
        },
        navigation: if window.get_navigation() == 1 {
            Navigation::TopBar
        } else {
            Navigation::Sidebar
        },
        services_view: if window.get_view() == 1 {
            ServicesView::Cards
        } else {
            ServicesView::List
        },
        advanced: window.get_advanced(),
        sidebar_collapsed: window.get_rail_wanted(),
    }
}

/// The settings as last written, to write only real changes: applying the
/// saved ones also fires the change handlers.
struct SettingsFile {
    path: std::path::PathBuf,
    last: RefCell<Settings>,
}

impl SettingsFile {
    fn save_if_changed(&self, window: &AppWindow) {
        let current = read_settings(window);
        if *self.last.borrow() == current {
            return;
        }
        match settings::save(&self.path, &current) {
            Ok(()) => *self.last.borrow_mut() = current,
            Err(err) => tracing::warn!("cannot save {}: {err}", self.path.display()),
        }
    }
}

/// Saves on every preference change. Slint runs change handlers on its next
/// event loop turn, so `main` saves once more after the window closes.
fn keep_settings(
    window: &AppWindow,
    path: Option<std::path::PathBuf>,
    saved: Settings,
) -> Option<Rc<SettingsFile>> {
    let file = Rc::new(SettingsFile {
        path: path?,
        last: RefCell::new(saved),
    });
    let weak = window.as_weak();
    let on_change = Rc::clone(&file);
    window.on_settings_changed(move || {
        if let Some(window) = weak.upgrade() {
            on_change.save_if_changed(&window);
        }
    });
    Some(file)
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
