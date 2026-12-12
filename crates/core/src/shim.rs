// SPDX-License-Identifier: GPL-3.0-or-later

//! What the PATH shim runs: the PHP version for a folder, nearest folder
//! first, and the Composer slot that PHP can run. Read straight from the
//! root's files, never from the agent.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::config::AppConfig;
use crate::layout::Layout;
use crate::slots::{SlotKey, Slots, Tool};
use crate::version::{Slot, Version};

/// Why the shim runs the PHP version it chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// A project in `etc/projects/` whose folder is this one.
    Project { id: String, folder: PathBuf },
    /// `[project] php` in the folder's `.ochre.toml`.
    OchreToml { folder: PathBuf },
    /// The folder's `.php-version`.
    PhpVersion { folder: PathBuf },
    /// `[php] default` in app.toml.
    Default,
    /// No default set: the newest installed version.
    Newest,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Project { id, folder } => {
                write!(
                    f,
                    "from {} (project {id})",
                    crate::layout::forward_slashes(folder)
                )
            }
            Reason::OchreToml { folder } => write!(
                f,
                "from {}",
                crate::layout::forward_slashes(&folder.join(OCHRE_TOML))
            ),
            Reason::PhpVersion { folder } => write!(
                f,
                "from {}",
                crate::layout::forward_slashes(&folder.join(PHP_VERSION))
            ),
            Reason::Default => f.write_str("the default in etc/app.toml"),
            Reason::Newest => f.write_str("the newest installed"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub slot: Slot,
    pub reason: Reason,
}

/// How to run the chosen PHP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhpRun {
    pub slot: Slot,
    pub version: Version,
    pub exe: PathBuf,
    /// The version's php.ini, when it exists (`-c`).
    pub ini: Option<PathBuf>,
    /// Its `conf.d`, for `PHP_INI_SCAN_DIR`.
    pub scan_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerRun {
    pub slot: Slot,
    pub version: Version,
    pub phar: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum ShimError {
    #[error("{} is missing: the shim must stay in <root>\\bin\\shim\\", .0.display())]
    NoRoot(PathBuf),
    #[error("cannot read {}: {detail}", path.display())]
    Unreadable { path: PathBuf, detail: String },
    #[error("{}: {detail}", path.display())]
    Invalid { path: PathBuf, detail: String },
    #[error(
        "PHP {slot} ({reason}) is not installed; installed: {}",
        list(installed)
    )]
    PhpNotInstalled {
        slot: Slot,
        reason: Reason,
        installed: Vec<Slot>,
    },
    #[error("no PHP version is installed: `ochre php install`")]
    NoPhp,
    #[error("Composer is not installed: `ochre composer install`")]
    NoComposer,
    #[error(
        "PHP {php} is too old for the installed Composer ({}): `ochre composer install 2.2`",
        list(installed)
    )]
    ComposerNeedsNewerPhp { php: Version, installed: Vec<Slot> },
}

fn list(slots: &[Slot]) -> String {
    if slots.is_empty() {
        return "none".to_owned();
    }
    slots
        .iter()
        .map(Slot::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

pub const OCHRE_TOML: &str = ".ochre.toml";
pub const PHP_VERSION: &str = ".php-version";

/// A project's folder and PHP version, read leniently: a project file the
/// agent would refuse still names its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectAt {
    id: String,
    folder: String,
    php: Option<Slot>,
}

/// What the shim reads from the root: app.toml, the installed slots and
/// the projects' folders.
#[derive(Debug, Clone)]
pub struct Root {
    layout: Layout,
    config: AppConfig,
    slots: Slots,
    projects: Vec<ProjectAt>,
}

impl Root {
    pub fn load(root: &Path) -> Result<Self, ShimError> {
        let layout = Layout::new(root);
        let app_toml = layout.app_toml();
        let text = match std::fs::read_to_string(&app_toml) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(ShimError::NoRoot(app_toml));
            }
            Err(err) => return Err(unreadable(&app_toml, &err)),
        };
        let config = AppConfig::parse(&text).map_err(|err| ShimError::Invalid {
            path: app_toml.clone(),
            detail: err.to_string(),
        })?;
        let slots = read_slots(&layout.state_file())?;
        let projects = read_projects(&layout.projects_dir());
        Ok(Root {
            layout,
            config,
            slots,
            projects,
        })
    }

    /// The PHP version for `folder`: at each folder from there up, a
    /// project there, its `.ochre.toml`, its `.php-version`; then the
    /// default. An error when that version is not installed.
    pub fn choose_php(&self, folder: &Path) -> Result<Choice, ShimError> {
        let choice = match self.nearest(folder)? {
            Some(choice) => choice,
            None => match self.config.php_default {
                Some(slot) => Choice {
                    slot,
                    reason: Reason::Default,
                },
                None => Choice {
                    slot: self
                        .installed(Tool::Php)
                        .last()
                        .copied()
                        .ok_or(ShimError::NoPhp)?,
                    reason: Reason::Newest,
                },
            },
        };
        let installed = self.installed(Tool::Php);
        if !installed.contains(&choice.slot) {
            return Err(ShimError::PhpNotInstalled {
                slot: choice.slot,
                reason: choice.reason,
                installed,
            });
        }
        Ok(choice)
    }

    fn nearest(&self, folder: &Path) -> Result<Option<Choice>, ShimError> {
        for dir in folder.ancestors() {
            let here = comparable(dir);
            if let Some(project) = self
                .projects
                .iter()
                .find(|project| project.folder == here && project.php.is_some())
                && let Some(slot) = project.php
            {
                return Ok(Some(Choice {
                    slot,
                    reason: Reason::Project {
                        id: project.id.clone(),
                        folder: dir.to_path_buf(),
                    },
                }));
            }
            if let Some(slot) = ochre_toml_php(&dir.join(OCHRE_TOML))? {
                return Ok(Some(Choice {
                    slot,
                    reason: Reason::OchreToml {
                        folder: dir.to_path_buf(),
                    },
                }));
            }
            if let Some(slot) = php_version_file(&dir.join(PHP_VERSION))? {
                return Ok(Some(Choice {
                    slot,
                    reason: Reason::PhpVersion {
                        folder: dir.to_path_buf(),
                    },
                }));
            }
        }
        Ok(None)
    }

    /// How to run an installed PHP version with its own php.ini and conf.d.
    pub fn php_run(&self, slot: Slot) -> Result<PhpRun, ShimError> {
        let key = SlotKey {
            tool: Tool::Php,
            slot,
        };
        let (version, folder) = self.active(key).ok_or_else(|| ShimError::PhpNotInstalled {
            slot,
            reason: Reason::Default,
            installed: self.installed(Tool::Php),
        })?;
        let ini = self.layout.php_ini(slot);
        let scan_dir = self.layout.php_conf_d(slot);
        Ok(PhpRun {
            slot,
            version,
            exe: self.layout.bin_dir(Tool::Php).join(folder).join("php.exe"),
            ini: ini.is_file().then_some(ini),
            scan_dir: scan_dir.is_dir().then_some(scan_dir),
        })
    }

    /// The Composer for a PHP version: `[composer] default` (slot `2`
    /// unless set), else another installed slot, newest first, whose
    /// `min-php` that PHP meets.
    pub fn composer_for(&self, php: Version) -> Result<ComposerRun, ShimError> {
        let installed = self.installed(Tool::Composer);
        if installed.is_empty() {
            return Err(ShimError::NoComposer);
        }
        let first = self.config.composer_default.unwrap_or(Slot::line(2));
        let order = std::iter::once(first).chain(
            installed
                .iter()
                .rev()
                .copied()
                .filter(|slot| *slot != first),
        );
        for slot in order {
            let key = SlotKey {
                tool: Tool::Composer,
                slot,
            };
            let Some((version, folder)) = self.active(key) else {
                continue;
            };
            let min = self
                .slots
                .get(key)
                .and_then(|record| record.patches.get(&version))
                .and_then(|patch| patch.min_php);
            if min.is_none_or(|min| php_id(php) >= min) {
                return Ok(ComposerRun {
                    slot,
                    version,
                    phar: self
                        .layout
                        .bin_dir(Tool::Composer)
                        .join(folder)
                        .join(crate::provider::composer::PHAR),
                });
            }
        }
        Err(ShimError::ComposerNeedsNewerPhp { php, installed })
    }

    fn installed(&self, tool: Tool) -> Vec<Slot> {
        self.slots
            .installed(tool)
            .map(|(key, _)| key.slot)
            .collect()
    }

    fn active(&self, key: SlotKey) -> Option<(Version, String)> {
        let version = self.slots.get(key)?.active?;
        Some((version, self.slots.active_folder(key)?))
    }
}

/// PHP's `PHP_VERSION_ID`: 8.4.28 is 80428.
pub fn php_id(version: Version) -> u32 {
    u32::from(version.major) * 10_000 + u32::from(version.minor) * 100 + u32::from(version.patch)
}

fn unreadable(path: &Path, err: &std::io::Error) -> ShimError {
    ShimError::Unreadable {
        path: path.to_path_buf(),
        detail: err.to_string(),
    }
}

/// A file's text; None when it does not exist.
fn read_optional(path: &Path) -> Result<Option<String>, ShimError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(unreadable(path, &err)),
    }
}

/// The slots in `run/state.json`; none when the agent has not written it.
fn read_slots(path: &Path) -> Result<Slots, ShimError> {
    #[derive(Deserialize)]
    struct State {
        #[serde(default)]
        slots: Option<Slots>,
    }
    let Some(text) = read_optional(path)? else {
        return Ok(Slots::default());
    };
    let state: State = serde_json::from_str(&text).map_err(|err| ShimError::Invalid {
        path: path.to_path_buf(),
        detail: err.to_string(),
    })?;
    Ok(state.slots.unwrap_or_default())
}

fn read_projects(dir: &Path) -> Vec<ProjectAt> {
    #[derive(Deserialize)]
    struct Fields {
        path: Option<String>,
        php: Option<String>,
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut projects = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(id) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".toml"))
        else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(fields) = toml::from_str::<Fields>(&text) else {
            continue;
        };
        let Some(folder) = fields.path else {
            continue;
        };
        projects.push(ProjectAt {
            id: id.to_owned(),
            folder: comparable(Path::new(&folder)),
            php: fields.php.and_then(|php| php.parse().ok()),
        });
    }
    projects.sort_by(|a, b| a.id.cmp(&b.id));
    projects
}

/// A folder as compared: forward slashes, lower case, no trailing slash.
fn comparable(path: &Path) -> String {
    let text = crate::layout::forward_slashes(path).to_lowercase();
    match text.strip_suffix('/') {
        Some(trimmed) if !trimmed.ends_with(':') => trimmed.to_owned(),
        _ => text,
    }
}

/// `[project] php` of a `.ochre.toml`; None when the file or the key is
/// missing.
fn ochre_toml_php(path: &Path) -> Result<Option<Slot>, ShimError> {
    #[derive(Deserialize)]
    struct File {
        project: Option<Project>,
    }
    #[derive(Deserialize)]
    struct Project {
        php: Option<String>,
    }
    let Some(text) = read_optional(path)? else {
        return Ok(None);
    };
    let invalid = |detail: String| ShimError::Invalid {
        path: path.to_path_buf(),
        detail,
    };
    let file: File = toml::from_str(&text).map_err(|err| invalid(err.message().to_owned()))?;
    file.project
        .and_then(|project| project.php)
        .map(|php| {
            Tool::Php
                .parse_slot(&php)
                .map_err(|err| invalid(format!("project.php: {err}")))
        })
        .transpose()
}

/// The first line of a `.php-version`: `8.4`, or a full version read as
/// its slot.
fn php_version_file(path: &Path) -> Result<Option<Slot>, ShimError> {
    let Some(text) = read_optional(path)? else {
        return Ok(None);
    };
    let line = text.lines().next().unwrap_or_default().trim();
    if line.is_empty() {
        return Ok(None);
    }
    if let Ok(version) = line.parse::<Version>() {
        return Ok(Some(version.slot()));
    }
    line.parse::<Slot>()
        .map(Some)
        .map_err(|err| ShimError::Invalid {
            path: path.to_path_buf(),
            detail: err.to_string(),
        })
}

/// The programs the shim stands in for.
pub const SHIMMED: [&str; 2] = ["php", "composer"];

/// A `Path` value with `entry` first, and no other copy of it.
pub fn path_with_first(text: &str, entry: &str) -> String {
    let rest = path_without(text, entry);
    if rest.is_empty() {
        entry.to_owned()
    } else {
        format!("{entry};{rest}")
    }
}

/// A `Path` value without `entry`; the other entries stay as written.
pub fn path_without(text: &str, entry: &str) -> String {
    text.split(';')
        .filter(|item| !same_entry(item, entry))
        .collect::<Vec<_>>()
        .join(";")
}

/// The PowerShell line that puts `folder` first in one window's `Path`, and
/// nowhere else.
pub fn one_window(folder: &str) -> String {
    format!("$env:Path = '{};' + $env:Path", folder.replace('\'', "''"))
}

/// Where `entry` is in a `Path` value, from 0.
pub fn path_position(text: &str, entry: &str) -> Option<usize> {
    text.split(';').position(|item| same_entry(item, entry))
}

fn same_entry(item: &str, entry: &str) -> bool {
    let trim = |text: &str| text.trim().trim_end_matches(['\\', '/']).to_lowercase();
    !item.trim().is_empty() && trim(item) == trim(entry)
}

/// `%NAME%` replaced by `lookup(NAME)`; an unknown name stays as written,
/// as Windows leaves it.
pub fn expand_vars(text: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => match lookup(&after[..end]) {
                Some(value) => {
                    out.push_str(&value);
                    rest = &after[end + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The first `php` and `composer` a terminal finds in `folders`, the
/// expanded entries that come before the shim's.
pub fn shadows(folders: &[String], exists: impl Fn(&Path) -> bool) -> Vec<(&'static str, PathBuf)> {
    SHIMMED
        .into_iter()
        .filter_map(|name| {
            folders
                .iter()
                .filter(|folder| !folder.trim().is_empty())
                .flat_map(|folder| {
                    [".com", ".exe", ".bat", ".cmd"]
                        .into_iter()
                        .map(move |ext| Path::new(folder.trim()).join(format!("{name}{ext}")))
                })
                .find(|path| exists(path))
                .map(|path| (name, path))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(PathBuf);

    impl Tree {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("ochre-shim-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Tree(dir)
        }

        fn file(&self, path: &str, text: &str) -> PathBuf {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        }

        fn dir(&self, path: &str) -> PathBuf {
            let path = self.0.join(path);
            std::fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const STATE: &str = r#"{"services": {"nginx": {"whatever": 1}}, "slots": {
        "php 8.4": {"active": "8.4.28", "patches": {"8.4.28": {"source": "download"}}},
        "php 8.5": {"active": "8.5.1", "patches": {"8.5.1": {"source": "download"}}},
        "php 7.1": {"active": "7.1.33", "patches": {"7.1.33": {"source": "manual", "folder": "old"}}},
        "composer 2": {"active": "2.11.3", "patches": {"2.11.3": {"source": "download", "min_php": 70205}}},
        "composer 2.2": {"active": "2.2.33", "patches": {"2.2.33": {"source": "download", "min_php": 50300}}}
    }}"#;

    fn root(tree: &Tree, app_toml: &str) -> Root {
        tree.file("root/etc/app.toml", app_toml);
        tree.file("root/run/state.json", STATE);
        let www = forward(&tree.0.join("www/shop"));
        tree.file(
            "root/etc/projects/shop.toml",
            &format!("name = \"Shop\"\npath = \"{www}\"\npreset = \"laravel\"\nphp = \"8.5\"\n"),
        );
        let site = forward(&tree.0.join("www/site"));
        tree.file(
            "root/etc/projects/site.toml",
            &format!("name = \"Site\"\npath = \"{site}/\"\npreset = \"static\"\n"),
        );
        Root::load(&tree.0.join("root")).unwrap()
    }

    fn forward(path: &Path) -> String {
        crate::layout::forward_slashes(path)
    }

    fn slot(text: &str) -> Slot {
        text.parse().unwrap()
    }

    #[test]
    fn the_nearest_folder_decides() {
        let tree = Tree::new("nearest");
        let root = root(&tree, "[php]\ndefault = \"8.4\"\n");
        let shop = tree.dir("www/shop/app/Http");
        let choice = root.choose_php(&shop).unwrap();
        assert_eq!(choice.slot, slot("8.5"));
        assert!(matches!(&choice.reason, Reason::Project { id, .. } if id == "shop"));
        let upper = PathBuf::from(forward(&tree.0.join("WWW/SHOP")).to_uppercase());
        assert_eq!(root.choose_php(&upper).unwrap().slot, slot("8.5"));

        // A .php-version under the project wins: it is nearer.
        tree.file("www/shop/legacy/.php-version", "7.1.33\nignored\n");
        let legacy = tree.dir("www/shop/legacy/src");
        let choice = root.choose_php(&legacy).unwrap();
        assert_eq!(choice.slot, slot("7.1"));
        assert_eq!(
            choice.reason,
            Reason::PhpVersion {
                folder: tree.0.join("www/shop/legacy")
            }
        );

        // .ochre.toml before .php-version in the same folder.
        tree.file("www/other/.ochre.toml", "[project]\nphp = \"8.5\"\n");
        tree.file("www/other/.php-version", "8.4");
        let choice = root.choose_php(&tree.0.join("www/other")).unwrap();
        assert_eq!(choice.slot, slot("8.5"));
        assert!(matches!(choice.reason, Reason::OchreToml { .. }));

        // A .ochre.toml without php, and a project without PHP, are passed over.
        tree.file("www/site/.ochre.toml", "[project]\npreset = \"static\"\n");
        let choice = root.choose_php(&tree.dir("www/site/css")).unwrap();
        assert_eq!(
            choice,
            Choice {
                slot: slot("8.4"),
                reason: Reason::Default
            }
        );
    }

    #[test]
    fn the_default_then_the_newest() {
        let tree = Tree::new("default");
        let root = root(&tree, "");
        let nowhere = tree.dir("elsewhere");
        assert_eq!(
            root.choose_php(&nowhere).unwrap(),
            Choice {
                slot: slot("8.5"),
                reason: Reason::Newest
            }
        );
        let root = root_with(
            &tree,
            "[php]
default = \"8.3\"
",
        );
        let err = root.choose_php(&nowhere).unwrap_err();
        assert_eq!(
            err.to_string(),
            "PHP 8.3 (the default in etc/app.toml) is not installed; installed: 7.1, 8.4, 8.5"
        );
    }

    #[test]
    fn bad_files_are_named() {
        let tree = Tree::new("bad");
        let root = root(&tree, "");
        let path = tree.file("www/bad/.php-version", "eight");
        let err = root.choose_php(&tree.0.join("www/bad")).unwrap_err();
        assert!(
            matches!(&err, ShimError::Invalid { path: at, .. } if *at == path),
            "{err}"
        );
        tree.file("www/toml/.ochre.toml", "[project\n");
        assert!(matches!(
            root.choose_php(&tree.0.join("www/toml")),
            Err(ShimError::Invalid { .. })
        ));
        assert!(matches!(
            Root::load(&tree.0.join("nothing")),
            Err(ShimError::NoRoot(_))
        ));
    }

    #[test]
    fn php_runs_with_its_own_ini() {
        let tree = Tree::new("run");
        let root = root(&tree, "");
        tree.file("root/etc/php/8.4/php.ini", "");
        let run = root.php_run(slot("8.4")).unwrap();
        assert_eq!(run.exe, tree.0.join("root/bin/php/8.4.28/php.exe"));
        assert_eq!(run.ini, Some(tree.0.join("root/etc/php/8.4/php.ini")));
        assert_eq!(run.scan_dir, None);
        let run = root.php_run(slot("7.1")).unwrap();
        assert_eq!(run.exe, tree.0.join("root/bin/php/old/php.exe"));
        assert_eq!(run.ini, None);
    }

    #[test]
    fn composer_follows_the_php_version() {
        let tree = Tree::new("composer");
        let root = root(&tree, "");
        let version = |text: &str| text.parse::<Version>().unwrap();
        let run = root.composer_for(version("8.4.28")).unwrap();
        assert_eq!(run.slot, Slot::line(2));
        assert_eq!(
            run.phar,
            tree.0.join("root/bin/composer/2.11.3/composer.phar")
        );
        assert_eq!(
            root.composer_for(version("7.2.5")).unwrap().slot,
            Slot::line(2)
        );
        assert_eq!(
            root.composer_for(version("7.1.33")).unwrap().slot,
            slot("2.2")
        );
        assert!(matches!(
            root.composer_for(version("5.2.0")),
            Err(ShimError::ComposerNeedsNewerPhp { .. })
        ));

        let root = root_with(&tree, "[composer]\ndefault = \"2.2\"\n");
        assert_eq!(
            root.composer_for(version("8.4.28")).unwrap().slot,
            slot("2.2")
        );
    }

    fn root_with(tree: &Tree, app_toml: &str) -> Root {
        tree.file("root/etc/app.toml", app_toml);
        Root::load(&tree.0.join("root")).unwrap()
    }

    #[test]
    fn the_shim_entry_comes_and_goes_exactly() {
        let entry = r"D:\ochre-dev\bin\shim";
        for before in [
            r"%USERPROFILE%\AppData\Local\Microsoft\WindowsApps;C:\Tools;",
            r"C:\Tools",
            "",
            ";;",
        ] {
            let on = path_with_first(before, entry);
            assert_eq!(path_position(&on, entry), Some(0), "{on}");
            assert_eq!(path_without(&on, entry), before);
        }
        let moved = path_with_first(r"C:\Tools;d:\ochre-dev\bin\shim\;C:\Bin", entry);
        assert_eq!(moved, r"D:\ochre-dev\bin\shim;C:\Tools;C:\Bin");
        assert_eq!(
            path_position(r"C:\Tools;D:\OCHRE-DEV\bin\shim", entry),
            Some(1)
        );
        assert_eq!(path_position(r"C:\Tools", entry), None);
    }

    #[test]
    fn the_one_window_line_quotes_the_folder() {
        assert_eq!(
            one_window(r"D:\Jane's $tack\bin\shim"),
            r"$env:Path = 'D:\Jane''s $tack\bin\shim;' + $env:Path"
        );
    }

    #[test]
    fn variables_expand_as_windows_does() {
        let lookup = |name: &str| {
            name.eq_ignore_ascii_case("USERPROFILE")
                .then(|| r"C:\Users\me".to_owned())
        };
        assert_eq!(
            expand_vars(r"%USERPROFILE%\bin", lookup),
            r"C:\Users\me\bin"
        );
        assert_eq!(expand_vars(r"%NOPE%\bin;50%", lookup), r"%NOPE%\bin;50%");
        assert_eq!(expand_vars("%%x", lookup), "%%x");
    }

    #[test]
    fn earlier_programs_shadow_the_shim() {
        let tree = Tree::new("shadow");
        tree.file("xampp/php/php.exe", "");
        tree.file("composer/composer.bat", "");
        let folders = [
            String::new(),
            forward(&tree.0.join("empty")),
            forward(&tree.0.join("xampp/php")),
            forward(&tree.0.join("composer")),
        ];
        let found = shadows(&folders, Path::is_file);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], ("php", Path::new(&folders[2]).join("php.exe")));
        assert_eq!(found[1].0, "composer");
        assert!(shadows(&folders[..2], Path::is_file).is_empty());
    }

    #[test]
    fn php_ids() {
        assert_eq!(php_id("8.4.28".parse().unwrap()), 80428);
        assert_eq!(php_id("7.2.5".parse().unwrap()), 70205);
    }
}
