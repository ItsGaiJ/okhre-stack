// SPDX-License-Identifier: GPL-3.0-or-later

//! The GUI's own preferences, per Windows user in `%APPDATA%\Okhre Stack\gui.toml`
//! (owner's decision): the GUI needs them before it reaches the agent, and may
//! not know the root folder then. The only file Okhre writes outside the root.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

/// Okhre, the default; Flat, the look before it; Crisp; Glass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Style {
    #[default]
    Okhre,
    Flat,
    Crisp,
    Glass,
}

/// The room rows and controls take, the same in every style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Density {
    #[default]
    Compact,
    Comfortable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Navigation {
    #[default]
    Sidebar,
    TopBar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ServicesView {
    #[default]
    List,
    Cards,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Settings {
    /// A bundled translation: "en" or "fr".
    pub language: String,
    pub appearance: Appearance,
    /// None until the user picks a style; Okhre is shown meanwhile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<Style>,
    pub density: Density,
    pub navigation: Navigation,
    pub services_view: ServicesView,
    /// Settings › Advanced › Show individual PHP processes.
    pub advanced: bool,
    /// Settings › Advanced › Show maintenance actions: rescan, clear the
    /// hosts block, untrust the CA.
    pub maintenance: bool,
    /// Versions › *Install from a file*.
    pub install_from_file: bool,
    pub sidebar_collapsed: bool,
    /// Versions › *Allow without a site*: the PHP versions the Services page
    /// lists, switched off, though no site uses them.
    pub allowed_php: Vec<String>,
    /// The first start's tour was finished or skipped.
    pub tour_seen: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: "en".to_owned(),
            appearance: Appearance::default(),
            style: None,
            density: Density::default(),
            navigation: Navigation::default(),
            services_view: ServicesView::default(),
            advanced: false,
            maintenance: false,
            install_from_file: false,
            sidebar_collapsed: false,
            allowed_php: Vec::new(),
            tour_seen: false,
        }
    }
}

/// None when APPDATA is not set; the settings then last for this run only.
pub fn path() -> Option<PathBuf> {
    okhre_platform::gui_settings::file()
}

/// A missing file gives the defaults; an unreadable one too, with a warning.
pub fn load(path: &Path) -> Settings {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Settings::default(),
        Err(err) => {
            tracing::warn!("cannot read {}: {err}", path.display());
            return Settings::default();
        }
    };
    parse(&text).unwrap_or_else(|err| {
        tracing::warn!("ignoring {}: {err}", path.display());
        Settings::default()
    })
}

fn parse(text: &str) -> Result<Settings, toml::de::Error> {
    toml::from_str(text)
}

/// Written next to the file and renamed over it, so a crash never leaves
/// half a file.
pub fn save(path: &Path, settings: &Settings) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = toml::to_string(settings).map_err(std::io::Error::other)?;
    let partial = path.with_extension("toml.partial");
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_toml() {
        let settings = Settings {
            language: "fr".to_owned(),
            appearance: Appearance::Dark,
            style: Some(Style::Flat),
            density: Density::Comfortable,
            navigation: Navigation::TopBar,
            services_view: ServicesView::Cards,
            advanced: true,
            maintenance: true,
            install_from_file: true,
            sidebar_collapsed: true,
            allowed_php: vec!["7.4".to_owned()],
            tour_seen: true,
        };
        let text = toml::to_string(&settings).unwrap();
        assert!(text.contains("tour-seen = true"), "{text}");
        assert!(text.contains("navigation = \"top-bar\""), "{text}");
        assert!(text.contains("style = \"flat\""), "{text}");
        assert!(text.contains("density = \"comfortable\""), "{text}");
        assert_eq!(parse(&text).unwrap(), settings);
    }

    #[test]
    fn missing_keys_take_their_default() {
        let settings = parse("appearance = \"light\"\n").unwrap();
        assert_eq!(settings.appearance, Appearance::Light);
        assert_eq!(settings.language, "en");
        assert_eq!(settings.navigation, Navigation::Sidebar);
        assert_eq!(settings.style, None);
        assert_eq!(settings.density, Density::Compact);
        assert!(!settings.tour_seen);
        assert!(!toml::to_string(&settings).unwrap().contains("style"));
    }

    #[test]
    fn reads_every_style() {
        for (name, style) in [
            ("okhre", Style::Okhre),
            ("flat", Style::Flat),
            ("crisp", Style::Crisp),
            ("glass", Style::Glass),
        ] {
            let settings = parse(&format!("style = \"{name}\"\n")).unwrap();
            assert_eq!(settings.style, Some(style), "{name}");
        }
    }

    #[test]
    fn save_then_load_and_bad_files() {
        let dir = std::env::temp_dir().join(format!("okhre-gui-settings-{}", std::process::id()));
        let path = dir.join("gui.toml");
        assert_eq!(load(&path), Settings::default());

        let settings = Settings {
            advanced: true,
            ..Settings::default()
        };
        save(&path, &settings).unwrap();
        assert_eq!(load(&path), settings);
        assert!(!path.with_extension("toml.partial").exists());

        std::fs::write(&path, "appearance = \"purple\"\n").unwrap();
        assert_eq!(load(&path), Settings::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
