// SPDX-License-Identifier: GPL-3.0-or-later

// No console window; output still reaches a parent terminal via attach_parent_console().
#![windows_subsystem = "windows"]

mod backend;
mod databases;
mod form;
mod icon;
mod notices;
mod schedules;
mod settings;
mod single;
mod sites;
mod state;
mod versions;
mod view;

// Slint-generated code calls unwrap() internally.
#[allow(clippy::unwrap_used)]
mod ui {
    slint::include_modules!();
}

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use anyhow::Context;
use okhre_proto::Tool;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use tokio::sync::mpsc::UnboundedSender;

use crate::backend::{Action, UiCommand};
use crate::form::FormData;
use crate::settings::Settings;
use crate::ui::AppWindow;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Short commit id, set by build.rs; empty outside a git checkout.
const BUILD: &str = env!("OKHRE_BUILD");

/// Bundled translations, in the order of the language switch in Settings.
const LANGUAGES: [&str; 2] = ["en", "fr"];

fn main() -> anyhow::Result<()> {
    okhre_platform::console::attach_parent_console();

    if std::env::args()
        .skip(1)
        .any(|a| a == "--version" || a == "-V")
    {
        // Not println!: a shell that does not wait for GUI apps may have closed
        // the pipe already, and println! panics on a failed write.
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "okhre-gui {VERSION} {BUILD}");
        return Ok(());
    }

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    if std::env::args().skip(1).any(|a| a == "--quit") {
        single::quit_open_window().context("cannot close the open window")?;
        return Ok(());
    }

    // Started by Windows at sign-in: the tray icon only, and the agent.
    let tray_only = std::env::args().skip(1).any(|a| a == "--tray");

    let claim = single::claim();
    if matches!(claim, single::Claim::Shown) {
        return Ok(());
    }

    slint::BackendSelector::new()
        .backend_name("winit".to_owned())
        .renderer_name("software".to_owned())
        .select()?;

    let window = AppWindow::new()?;
    let tray = match ui::OkhreTray::new() {
        Ok(tray) => {
            tray.set_logo(tray_icon());
            Some(tray)
        }
        Err(err) => {
            tracing::warn!("no tray icon: {err}");
            None
        }
    };
    if let single::Claim::Held(holder) = claim {
        let weak = window.as_weak();
        let served = holder.serve(
            move || {
                let _ = weak.upgrade_in_event_loop(|window| bring_to_front(&window));
            },
            || {
                let _ = slint::invoke_from_event_loop(|| {
                    let _ = slint::quit_event_loop();
                });
            },
        );
        if let Err(err) = served {
            tracing::warn!("cannot answer later windows: {err}");
        }
    }
    window.set_app_version(VERSION.into());
    // A release is built from its tag, so its version already names the code.
    window.set_build(if cfg!(debug_assertions) { BUILD } else { "" }.into());
    let settings_path = settings::path();
    let saved = settings_path
        .as_deref()
        .and_then(settings::load)
        .unwrap_or_else(default_settings);
    apply_settings(&window, &saved);
    let allowed_php = saved.allowed_php.clone();
    let settings_file = keep_settings(&window, settings_path, saved);
    let commands = backend::spawn(view::Ui::new(&window, tray.as_ref()))?;
    let _ = commands.send(UiCommand::AllowedPhp(allowed_php));
    connect_reset(&window, settings_file.clone(), &commands);
    connect_uninstalled(&window, settings_file.clone());
    connect_callbacks(&window, &commands);
    connect_autostart(&window);
    if let Some(tray) = &tray {
        connect_tray(tray, &window);
    }
    // Closing the window hides it in the tray; without a tray it ends the
    // GUI. The agent keeps its services running either way.
    let in_tray = tray.is_some();
    window.window().on_close_requested(move || {
        if !in_tray {
            let _ = slint::quit_event_loop();
        }
        slint::CloseRequestResponse::HideWindow
    });
    if tray_only && in_tray {
        let _ = commands.send(UiCommand::StartAgent);
    } else {
        window.show()?;
    }
    slint::run_event_loop_until_quit()?;
    if let Some(file) = settings_file {
        file.save_if_changed(&window);
    }
    // Dropping the tray takes its icon out of the notification area.
    drop(tray);
    Ok(())
}

fn bring_to_front(window: &AppWindow) {
    // The Run key may have been changed meanwhile, by hand or elsewhere.
    window.set_start_with_windows(autostart_on());
    window.window().set_minimized(false);
    if let Err(err) = window.show() {
        tracing::warn!("cannot show the window: {err}");
    }
}

fn connect_tray(tray: &ui::OkhreTray, window: &AppWindow) {
    let weak = window.as_weak();
    tray.on_open_window(move || {
        if let Some(window) = weak.upgrade() {
            bring_to_front(&window);
        }
    });

    let weak = window.as_weak();
    tray.on_quit(move || {
        if let Some(window) = weak.upgrade() {
            let _ = window.hide();
        }
        let _ = slint::quit_event_loop();
    });
}

/// The app icon at the notification area's size, from the programs' .ico.
fn tray_icon() -> slint::Image {
    icon::frame(okhre_platform::system::small_icon_size()).unwrap_or_default()
}

/// Whether the `Run` key starts Okhre; off when it cannot be read.
fn autostart_on() -> bool {
    match okhre_platform::autostart::command() {
        Ok(command) => command.is_some(),
        Err(err) => {
            tracing::warn!("cannot read the Run key: {err}");
            false
        }
    }
}

fn set_autostart(on: bool) -> Result<(), String> {
    let command = if on {
        let exe = std::env::current_exe().map_err(|err| err.to_string())?;
        Some(okhre_platform::autostart::command_line(&exe, "--tray"))
    } else {
        None
    };
    okhre_platform::autostart::set(command.as_deref()).map_err(|err| err.to_string())
}

fn connect_autostart(window: &AppWindow) {
    window.set_start_with_windows(autostart_on());
    let weak = window.as_weak();
    window.on_set_start_with_windows(move |on| {
        let Some(window) = weak.upgrade() else {
            return;
        };
        match set_autostart(on) {
            Ok(()) => tracing::info!(on, "autostart_set"),
            Err(err) => window.set_notice(view::ui_notice(view::NoticeView::new(
                "autostart_failed",
                &err,
                "",
            ))),
        }
        window.set_start_with_windows(autostart_on());
    });
}

/// The first start's settings: the window in Windows' language when it has
/// that translation, English otherwise.
fn default_settings() -> Settings {
    let language = okhre_platform::system::ui_language()
        .filter(|code| LANGUAGES.contains(&code.as_str()))
        .unwrap_or_else(|| LANGUAGES[0].to_owned());
    Settings {
        language,
        ..Settings::default()
    }
}

fn apply_settings(window: &AppWindow, settings: &Settings) {
    use crate::settings::{Appearance, Density, Navigation, ServicesView, Style};
    let index = LANGUAGES
        .iter()
        .position(|code| *code == settings.language)
        .unwrap_or(0);
    if let Err(err) = slint::select_bundled_translation(LANGUAGES[index]) {
        tracing::warn!("cannot select the {} translation: {err}", LANGUAGES[index]);
    }
    window.set_language(i32::try_from(index).unwrap_or(0));
    let theme = window.global::<ui::Theme>();
    theme.set_appearance(match settings.appearance {
        Appearance::System => ui::Appearance::System,
        Appearance::Light => ui::Appearance::Light,
        Appearance::Dark => ui::Appearance::Dark,
    });
    theme.set_style(match settings.style.unwrap_or_default() {
        Style::Okhre => ui::Style::Okhre,
        Style::Flat => ui::Style::Flat,
        Style::Crisp => ui::Style::Crisp,
        Style::Glass => ui::Style::Glass,
    });
    window.set_style_chosen(settings.style.is_some());
    theme.set_density(match settings.density {
        Density::Compact => ui::Density::Compact,
        Density::Comfortable => ui::Density::Comfortable,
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
    window.set_maintenance(settings.maintenance);
    window.set_install_from_file(settings.install_from_file);
    window.set_rail_wanted(settings.sidebar_collapsed);
    window.set_tour_seen(settings.tour_seen);
    window.set_allowed_php(ModelRc::from(Rc::new(VecModel::from(
        settings
            .allowed_php
            .iter()
            .map(SharedString::from)
            .collect::<Vec<_>>(),
    ))));
}

fn allowed_php(window: &AppWindow) -> Vec<String> {
    window
        .get_allowed_php()
        .iter()
        .map(|slot| slot.to_string())
        .collect()
}

/// The code of the language the window shows, such as `fr`.
fn language_code(window: &AppWindow) -> &'static str {
    usize::try_from(window.get_language())
        .ok()
        .and_then(|index| LANGUAGES.get(index))
        .copied()
        .unwrap_or(LANGUAGES[0])
}

fn read_settings(window: &AppWindow) -> Settings {
    use crate::settings::{Appearance, Density, Navigation, ServicesView, Style};
    let theme = window.global::<ui::Theme>();
    let language = language_code(window);
    Settings {
        language: language.to_owned(),
        appearance: match theme.get_appearance() {
            ui::Appearance::System => Appearance::System,
            ui::Appearance::Light => Appearance::Light,
            ui::Appearance::Dark => Appearance::Dark,
        },
        style: window.get_style_chosen().then(|| match theme.get_style() {
            ui::Style::Okhre => Style::Okhre,
            ui::Style::Flat => Style::Flat,
            ui::Style::Crisp => Style::Crisp,
            ui::Style::Glass => Style::Glass,
        }),
        density: match theme.get_density() {
            ui::Density::Compact => Density::Compact,
            ui::Density::Comfortable => Density::Comfortable,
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
        maintenance: window.get_maintenance(),
        install_from_file: window.get_install_from_file(),
        sidebar_collapsed: window.get_rail_wanted(),
        allowed_php: allowed_php(window),
        tour_seen: window.get_tour_seen(),
    }
}

/// The settings as last written, to write only real changes: applying the
/// saved ones also fires the change handlers.
struct SettingsFile {
    path: std::path::PathBuf,
    last: RefCell<Settings>,
    /// Remove Okhre from Windows took the file away: it stays away.
    removed: Cell<bool>,
}

impl SettingsFile {
    fn save_if_changed(&self, window: &AppWindow) {
        if self.removed.get() {
            return;
        }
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
        removed: Cell::new(false),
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

/// Settings › Reset: the defaults on screen, and no file left behind until a
/// setting is changed again.
fn connect_reset(
    window: &AppWindow,
    file: Option<Rc<SettingsFile>>,
    commands: &UnboundedSender<UiCommand>,
) {
    let commands = commands.clone();
    let weak = window.as_weak();
    window.on_reset_settings(move || {
        let Some(window) = weak.upgrade() else {
            return;
        };
        let defaults = default_settings();
        if let Some(file) = &file {
            // Set first, so the change handlers the defaults fire write nothing.
            *file.last.borrow_mut() = defaults.clone();
            match okhre_platform::gui_settings::remove(&file.path) {
                Ok(_) => tracing::info!("removed {}", file.path.display()),
                Err(err) => tracing::warn!("cannot remove {}: {err}", file.path.display()),
            }
        }
        apply_settings(&window, &defaults);
        let _ = commands.send(UiCommand::AllowedPhp(defaults.allowed_php));
    });
}

/// The last step of Remove Okhre from Windows: the window and its tray icon
/// go, and nothing writes the settings again.
fn connect_uninstalled(window: &AppWindow, file: Option<Rc<SettingsFile>>) {
    let weak = window.as_weak();
    window.on_uninstall_close(move || {
        if let Some(file) = &file {
            file.removed.set(true);
        }
        if let Some(window) = weak.upgrade() {
            let _ = window.hide();
        }
        let _ = slint::quit_event_loop();
    });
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
    window.on_toggle_commands(move |site| to_backend(UiCommand::ToggleCommands(site.into())));

    let to_backend = send(commands);
    window.on_start_agent(move || to_backend(UiCommand::StartAgent));

    let to_backend = send(commands);
    let weak = window.as_weak();
    window.on_refresh_load(move || {
        let shown = weak
            .upgrade()
            .is_some_and(|window| window.window().is_visible() && !window.window().is_minimized());
        if shown {
            to_backend(UiCommand::RefreshLoad);
        }
    });

    connect_sites(window, commands);
    connect_versions(window, commands);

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

fn tool(name: &str) -> Tool {
    match name {
        "nginx" => Tool::Nginx,
        "mysql" => Tool::Mysql,
        "redis" => Tool::Redis,
        "mailpit" => Tool::Mailpit,
        "rustfs" => Tool::Rustfs,
        "composer" => Tool::Composer,
        _ => Tool::Php,
    }
}

fn sender(commands: &UnboundedSender<UiCommand>) -> impl Fn(UiCommand) + 'static {
    let commands = commands.clone();
    move |command| {
        let _ = commands.send(command);
    }
}

fn connect_sites(window: &AppWindow, commands: &UnboundedSender<UiCommand>) {
    let to_backend = sender(commands);
    let weak = window.as_weak();
    window.on_pick_folder(move |title| {
        let for_form = weak.upgrade().is_some_and(|w| {
            let form = w.get_form();
            form.open && form.editing
        });
        to_backend(UiCommand::PickFolder {
            title: title.into(),
            for_form,
        });
    });

    let to_backend = sender(commands);
    window.on_new_site(move || to_backend(UiCommand::NewSite));

    let to_backend = sender(commands);
    window.on_folder_entered(move |path| {
        to_backend(UiCommand::Done(backend::Done::FolderPicked {
            path: std::path::PathBuf::from(path.as_str()),
            for_form: false,
        }));
    });

    let weak = window.as_weak();
    window.on_preset_chosen(move |preset| {
        let Some(window) = weak.upgrade() else {
            return;
        };
        let mut form = window.get_form();
        form.docroot = form::docroot_after(&form.preset, &preset, &form.docroot).into();
        form.php_allowed = okhre_core::project::php_allowed(&preset);
        if !form.php_allowed {
            form.php = "".into();
        } else if form.php.is_empty() {
            form.php = window.get_php_slots().row_data(0).unwrap_or_default();
        }
        form.preset = preset;
        window.set_form(form);
    });

    let weak = window.as_weak();
    window.on_add_domain(move |text| {
        let Some(window) = weak.upgrade() else {
            return;
        };
        let mut errors = window.get_form_errors();
        errors.domains = ui::Notice::default();
        match form::check(&text) {
            Err(body) => {
                errors.domains = view::ui_notice(backend::agent_notice(&body));
            }
            Ok((clean, warning)) => {
                let domains = window.get_form_domains();
                if let Some(model) = domains.as_any().downcast_ref::<VecModel<ui::DomainRow>>()
                    && !model.iter().any(|row| row.name == clean.as_str())
                {
                    model.push(ui::DomainRow {
                        name: clean.as_str().into(),
                        warning: warning
                            .map(|code| view::domain_warning(code, &clean))
                            .unwrap_or_default(),
                    });
                }
            }
        }
        window.set_form_errors(errors);
    });

    let weak = window.as_weak();
    window.on_remove_domain(move |index| {
        let Some(window) = weak.upgrade() else {
            return;
        };
        let domains = window.get_form_domains();
        if let Some(model) = domains.as_any().downcast_ref::<VecModel<ui::DomainRow>>()
            && let Ok(index) = usize::try_from(index)
            && index < model.row_count()
        {
            model.remove(index);
        }
    });

    let to_backend = sender(commands);
    let weak = window.as_weak();
    window.on_save_site(move || {
        let Some(window) = weak.upgrade() else {
            return;
        };
        let form = window.get_form();
        let data = FormData {
            editing: form.editing,
            id: form.id.into(),
            path: form.path.into(),
            name: form.name.into(),
            preset: form.preset.into(),
            docroot: form.docroot.into(),
            php: form.php.into(),
            domains: window
                .get_form_domains()
                .iter()
                .map(|row| row.name.into())
                .collect(),
            tls: form.tls,
            proxy_port: form.proxy_port.into(),
            approve: (!form.editing && form.approve && !form.shared_hash.is_empty())
                .then(|| form.shared_hash.into()),
        };
        window.set_form_errors(ui::FormErrors::default());
        to_backend(UiCommand::SaveSite(data));
    });

    let to_backend = sender(commands);
    window.on_install_need(move |need| {
        to_backend(UiCommand::Install {
            tool: tool(&need.tool),
            version: need.slot.into(),
            unverified: false,
        });
    });
    let to_backend = sender(commands);
    window.on_turn_on_need(move |need| {
        to_backend(UiCommand::SetRun {
            tool: tool(&need.tool),
            slot: need.slot.into(),
            on: true,
        });
    });
    let to_backend = sender(commands);
    window.on_share_site(move |id| to_backend(UiCommand::ShareSite(id.into())));
    let to_backend = sender(commands);
    window.on_write_shared(move |id, replace| {
        to_backend(UiCommand::WriteShared {
            id: id.into(),
            force: replace,
        });
    });
    let to_backend = sender(commands);
    window.on_approve_shared(move |id, hash| {
        to_backend(UiCommand::ApproveShared {
            id: id.into(),
            hash: hash.into(),
        });
    });

    let weak = window.as_weak();
    window.on_open_url(move |url| {
        // Only the agent's own addresses.
        if url.starts_with("http://") || url.starts_with("https://") {
            open_in_shell(&weak, &url);
        }
    });

    let weak = window.as_weak();
    window.on_open_folder(move |path| {
        if std::path::Path::new(path.as_str()).is_dir() {
            open_in_shell(&weak, &path.replace('/', "\\"));
        }
    });

    let weak = window.as_weak();
    window.on_open_terminal(move |path| {
        let folder = path.replace('/', "\\");
        let Some(window) = weak.upgrade() else {
            return;
        };
        if !std::path::Path::new(&folder).is_dir() {
            return;
        }
        let terminals = window.get_terminals();
        let shim =
            (terminals.ready && !terminals.folder.is_empty()).then(|| terminals.folder.to_string());
        let env_path = terminal_path(shim.as_deref());
        if let Err(err) = okhre_platform::launch::open_terminal(
            std::path::Path::new(&folder),
            std::ffi::OsStr::new(&env_path),
        ) {
            window.set_notice(view::ui_notice(view::NoticeView::new(
                "open_failed",
                &folder,
                &err.to_string(),
            )));
        }
    });

    let to_backend = sender(commands);
    window.on_site_enabled(move |id, on| to_backend(UiCommand::SetSiteEnabled(id.into(), on)));
    let to_backend = sender(commands);
    window.on_edit_site(move |id| to_backend(UiCommand::EditSite(id.into())));
    let to_backend = sender(commands);
    window.on_eject(move |id, eject| to_backend(UiCommand::Eject(id.into(), eject)));
    let to_backend = sender(commands);
    window.on_remove_site(move |id| to_backend(UiCommand::RemoveSite(id.into())));
    let to_backend = sender(commands);
    window.on_save_process(move |panel| {
        to_backend(UiCommand::SaveProcess {
            project: panel.slot.into(),
            original: panel.original.into(),
            name: panel.name.into(),
            cmd: panel.cmd.into(),
            cwd: panel.folder.into(),
            autostart: panel.autostart,
            restart: panel.restart.into(),
        });
    });
    let to_backend = sender(commands);
    window.on_remove_process(move |project, name| {
        to_backend(UiCommand::RemoveProcess {
            project: project.into(),
            name: name.into(),
        });
    });
    let to_backend = sender(commands);
    window.on_save_schedule(move |panel| {
        to_backend(UiCommand::SaveSchedule {
            project: panel.slot.into(),
            edited: panel
                .original
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1)),
            when: panel.when.into(),
            time: panel.time.into(),
            weekday: panel.weekday.into(),
            cron: panel.cron.into(),
            cmd: panel.cmd.into(),
        });
    });
    let to_backend = sender(commands);
    window.on_remove_schedule(move |project, index| {
        if let Ok(index) = index.parse::<usize>() {
            to_backend(UiCommand::RemoveSchedule {
                project: project.into(),
                index,
            });
        }
    });
    let to_backend = sender(commands);
    window.on_run_schedule(move |project, index| {
        if let Ok(index) = usize::try_from(index) {
            to_backend(UiCommand::RunSchedule {
                project: project.into(),
                index,
            });
        }
    });
    let to_backend = sender(commands);
    window.on_update_hosts(move || to_backend(UiCommand::UpdateHosts));
    let to_backend = sender(commands);
    window.on_clear_hosts(move || to_backend(UiCommand::ClearHosts));
    let to_backend = sender(commands);
    window.on_untrust(move || to_backend(UiCommand::Untrust));
    let to_backend = sender(commands);
    window.on_uninstall_find(move || to_backend(UiCommand::UninstallFind));
    let to_backend = sender(commands);
    window.on_uninstall_run(move || to_backend(UiCommand::UninstallRun));
    let to_backend = sender(commands);
    window.on_rescan(move || to_backend(UiCommand::Rescan));

    let to_backend = sender(commands);
    window.on_notice_action(move |action, target| {
        to_backend(match action.as_str() {
            "update_hosts" => UiCommand::UpdateHosts,
            "trust" => UiCommand::Trust,
            _ => UiCommand::Act {
                action: Action::Restart,
                target: target.into(),
            },
        });
    });
    let to_backend = sender(commands);
    window.on_dismiss_status(move |notice| {
        to_backend(UiCommand::DismissStatus(view::notice_view(notice)));
    });
}

fn connect_versions(window: &AppWindow, commands: &UnboundedSender<UiCommand>) {
    let to_backend = sender(commands);
    window.on_check_updates(move || to_backend(UiCommand::CheckUpdates));
    let to_backend = sender(commands);
    window.on_show_offers(move |name| to_backend(UiCommand::ShowOffers(tool(&name))));
    let to_backend = sender(commands);
    window.on_install(move |name, version, unverified| {
        to_backend(UiCommand::Install {
            tool: tool(&name),
            version: version.into(),
            unverified,
        });
    });
    let to_backend = sender(commands);
    window.on_update_slot(move |name, slot| {
        to_backend(UiCommand::UpdateSlot {
            tool: tool(&name),
            slot: slot.into(),
        });
    });
    let to_backend = sender(commands);
    window.on_rollback(move |name, slot| {
        to_backend(UiCommand::Rollback {
            tool: tool(&name),
            slot: slot.into(),
        });
    });
    let to_backend = sender(commands);
    window.on_use_nginx(move |slot| to_backend(UiCommand::UseNginx(slot.into())));
    let to_backend = sender(commands);
    window.on_remove_slot(move |name, slot, delete_data| {
        to_backend(UiCommand::RemoveSlot {
            tool: tool(&name),
            slot: slot.into(),
            delete_data,
        });
    });
    let to_backend = sender(commands);
    window.on_install_file(move |name, title| {
        to_backend(UiCommand::InstallFile {
            tool: tool(&name),
            title: title.into(),
        });
    });
    let to_backend = sender(commands);
    let weak = window.as_weak();
    window.on_allow_php(move |slot, on| {
        if let Some(window) = weak.upgrade() {
            let mut slots = allowed_php(&window);
            slots.retain(|known| known != slot.as_str());
            if on {
                slots.push(slot.to_string());
                slots.sort();
            }
            window.set_allowed_php(ModelRc::from(Rc::new(VecModel::from(
                slots.iter().map(SharedString::from).collect::<Vec<_>>(),
            ))));
            window.invoke_settings_changed();
        }
        to_backend(UiCommand::AllowPhp {
            slot: slot.into(),
            on,
        });
    });
    let to_backend = sender(commands);
    window.on_set_shim(move |on| to_backend(UiCommand::SetShim(on)));
    let to_backend = sender(commands);
    window.on_check_app_update(move || to_backend(UiCommand::CheckAppUpdate));
    let weak = window.as_weak();
    window.global::<ui::Help>().on_open(move |page| {
        let language = weak
            .upgrade()
            .map_or(LANGUAGES[0], |window| language_code(&window));
        open_in_shell(&weak, &guide_url(&page, language));
    });
    let to_backend = sender(commands);
    window.on_set_php_default(move |slot| to_backend(UiCommand::SetPhpDefault(slot.into())));
    let to_backend = sender(commands);
    window.on_xdebug(move |slot, on, unverified| {
        to_backend(UiCommand::Xdebug {
            slot: slot.into(),
            on,
            unverified,
        });
    });
    let to_backend = sender(commands);
    window.on_save_pool(move |slot, min, max, idle| {
        to_backend(UiCommand::SavePool {
            slot: slot.into(),
            min: min.into(),
            max: max.into(),
            idle: idle.into(),
        });
    });
    connect_services(window, commands);
}

/// The MySQL, Redis, Mailpit and RustFS rows, and the databases panel.
fn connect_services(window: &AppWindow, commands: &UnboundedSender<UiCommand>) {
    let to_backend = sender(commands);
    window.on_set_run(move |name, slot, on| {
        to_backend(UiCommand::SetRun {
            tool: tool(&name),
            slot: slot.into(),
            on,
        });
    });
    let to_backend = sender(commands);
    window.on_show_connection(move |name, slot, database| {
        to_backend(UiCommand::ShowConnection {
            tool: tool(&name),
            slot: slot.into(),
            database: database.into(),
        });
    });
    let to_backend = sender(commands);
    window.on_open_databases(move |slot| to_backend(UiCommand::OpenDatabases(slot.into())));
    let to_backend = sender(commands);
    window.on_create_database(move |slot, name| {
        to_backend(UiCommand::CreateDatabase {
            slot: slot.into(),
            name: name.into(),
        });
    });
    let to_backend = sender(commands);
    window.on_drop_database(move |slot, name| {
        to_backend(UiCommand::DropDatabase {
            slot: slot.into(),
            name: name.into(),
        });
    });
    let to_backend = sender(commands);
    window.on_open_database(move |client, slot, name| {
        to_backend(UiCommand::OpenDatabase {
            client: client.into(),
            slot: slot.into(),
            name: name.into(),
        });
    });
}

/// A terminal's `Path`: Okhre's `php` and `composer` first when they are
/// there, then the machine's and the user's as Windows gives them to a new
/// program, so what was installed since this window started is found; this
/// window's own when neither can be read.
fn terminal_path(shim: Option<&str>) -> String {
    let expand = |value: okhre_platform::env::PathValue| {
        if value.expand {
            okhre_core::shim::expand_vars(&value.text, |name| std::env::var(name).ok())
        } else {
            value.text
        }
    };
    let fresh: Vec<String> = okhre_platform::env::machine_path()
        .map(expand)
        .into_iter()
        .chain(okhre_platform::env::user_path().ok().flatten().map(expand))
        .filter(|part| !part.is_empty())
        .collect();
    let rest = if fresh.is_empty() {
        std::env::var("Path").unwrap_or_default()
    } else {
        fresh.join(";")
    };
    match shim {
        Some(shim) => format!("{shim};{rest}"),
        None => rest,
    }
}

/// A page of the guide on the repository, such as `sites.md` or
/// `window.md#settings`, in the window's language.
fn guide_url(page: &str, language: &str) -> String {
    let guide = concat!(env!("CARGO_PKG_REPOSITORY"), "/blob/main/guide");
    if language != "fr" {
        return format!("{guide}/{page}");
    }
    let (file, anchor) = page.split_once('#').unwrap_or((page, ""));
    // The French headings, so their anchors, differ from the English ones.
    let anchor = match anchor {
        "pages" => "#les-pages",
        "settings" => "#les-r%C3%A9glages",
        _ => "",
    };
    format!("{guide}/fr/{file}{anchor}")
}

/// Opens a web address in the default browser, or a folder in Explorer.
fn open_in_shell(window: &slint::Weak<AppWindow>, target: &str) {
    let opened = okhre_platform::system::explorer()
        .map_err(|err| err.to_string())
        .and_then(|explorer| {
            std::process::Command::new(explorer)
                .arg(target)
                .spawn()
                .map(drop)
                .map_err(|err| err.to_string())
        });
    if let Err(err) = opened
        && let Some(window) = window.upgrade()
    {
        window.set_notice(view::ui_notice(view::NoticeView::new(
            "open_failed",
            target,
            &err,
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_french_window_opens_the_french_guide() {
        let guide = concat!(env!("CARGO_PKG_REPOSITORY"), "/blob/main/guide");
        assert_eq!(guide_url("sites.md", "en"), format!("{guide}/sites.md"));
        assert_eq!(
            guide_url("window.md#settings", "en"),
            format!("{guide}/window.md#settings")
        );
        assert_eq!(guide_url("sites.md", "fr"), format!("{guide}/fr/sites.md"));
        assert_eq!(
            guide_url("window.md#pages", "fr"),
            format!("{guide}/fr/window.md#les-pages")
        );
        assert_eq!(
            guide_url("window.md#settings", "fr"),
            format!("{guide}/fr/window.md#les-r%C3%A9glages")
        );
        assert_eq!(
            guide_url("window.md#styles", "fr"),
            format!("{guide}/fr/window.md")
        );
    }
}
