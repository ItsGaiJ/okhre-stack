// SPDX-License-Identifier: GPL-3.0-or-later

//! What `okhre uninstall` decides without Windows: whether a *Start with
//! Windows* value starts this folder's window, and which projects keep a
//! `.okhre.toml`.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::layout::{Layout, forward_slashes};
use crate::okhre_toml;

/// A project whose folder holds a `.okhre.toml`. The file belongs to the
/// project and stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedProject {
    pub id: String,
    pub folder: PathBuf,
}

/// Whether `command`, a `Run` value, starts `exe`: its program, quoted or
/// not, is that file.
pub fn runs(command: &str, exe: &Path) -> bool {
    let command = command.trim();
    let program = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or_default(),
        None => command.split_whitespace().next().unwrap_or_default(),
    };
    !program.is_empty() && comparable(Path::new(program)) == comparable(exe)
}

/// The root's projects whose folder holds a `.okhre.toml`, by id. A project
/// file the agent would refuse still names its folder.
pub fn projects_with_file(layout: &Layout) -> Vec<SharedProject> {
    #[derive(Deserialize)]
    struct Fields {
        path: Option<String>,
    }
    let Ok(entries) = std::fs::read_dir(layout.projects_dir()) else {
        return Vec::new();
    };
    let mut projects: Vec<SharedProject> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let id = path
                .file_name()?
                .to_str()?
                .strip_suffix(".toml")?
                .to_owned();
            let text = std::fs::read_to_string(&path).ok()?;
            let folder = PathBuf::from(toml::from_str::<Fields>(&text).ok()?.path?);
            folder
                .join(okhre_toml::FILE)
                .is_file()
                .then_some(SharedProject { id, folder })
        })
        .collect();
    projects.sort_by(|a, b| a.id.cmp(&b.id));
    projects
}

fn comparable(path: &Path) -> String {
    forward_slashes(path).trim_end_matches('/').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_reads_the_program_quoted_or_not() {
        let exe = Path::new(r"D:\Okhre Stack\okhre-gui.exe");
        assert!(runs(r#""D:\Okhre Stack\okhre-gui.exe" --tray"#, exe));
        assert!(runs(r#"  "d:/okhre stack/OKHRE-GUI.EXE""#, exe));
        assert!(runs(
            r"C:\Okhre\okhre-gui.exe --tray",
            Path::new(r"C:\Okhre\okhre-gui.exe")
        ));
        assert!(!runs(r#""E:\Other\okhre-gui.exe" --tray"#, exe));
        assert!(!runs(r"D:\Okhre Stack\okhre-gui.exe --tray", exe));
        assert!(!runs("", exe));
    }

    #[test]
    fn projects_with_file_names_only_folders_that_hold_one() {
        let base = std::env::temp_dir().join(format!("okhre-uninstall-{}", std::process::id()));
        let layout = Layout::new(base.join("root"));
        let shop = base.join("shop");
        let blog = base.join("blog");
        std::fs::create_dir_all(layout.projects_dir()).unwrap();
        std::fs::create_dir_all(&shop).unwrap();
        std::fs::create_dir_all(&blog).unwrap();
        std::fs::write(shop.join(okhre_toml::FILE), "").unwrap();
        let file = |id: &str, folder: &Path| {
            std::fs::write(
                layout.project_file(id),
                format!("path = {:?}\nenabled = true\n", forward_slashes(folder)),
            )
            .unwrap();
        };
        file("shop", &shop);
        file("blog", &blog);
        std::fs::write(layout.projects_dir().join("broken.toml"), "path = ").unwrap();
        std::fs::write(layout.projects_dir().join("shop.nginx.conf"), "").unwrap();

        let found = projects_with_file(&layout);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "shop");
        assert_eq!(comparable(&found[0].folder), comparable(&shop));
        std::fs::remove_dir_all(base).unwrap();
    }
}
