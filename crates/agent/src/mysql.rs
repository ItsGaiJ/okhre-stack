// SPDX-License-Identifier: GPL-3.0-or-later

//! A MySQL slot beyond running it: its databases, through the slot's own
//! `mysql.exe` as root, and the copies of its data folder an update makes
//! so a rollback can put the data back.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::Context;
use ochre_core::database;
use ochre_core::layout::Layout;
use ochre_core::version::{Slot, Version};

use crate::error::AgentError;
use crate::extract::remove_if_present;
use crate::process::Spawner;

const CLIENT_TIMEOUT: Duration = Duration::from_secs(30);
const RENAME_TRIES: u32 = 20;
const RENAME_WAIT: Duration = Duration::from_millis(250);

/// The slot's `bin/mysql.exe`, connecting as `root` over TCP like a project.
pub struct Client {
    pub exe: PathBuf,
    pub port: u16,
}

impl Client {
    /// Runs `sql` and returns what it printed, one row per line.
    pub async fn run(&self, spawner: Spawner, sql: &str) -> anyhow::Result<String> {
        let args = [
            "--user=root".to_owned(),
            "--host=127.0.0.1".to_owned(),
            format!("--port={}", self.port),
            "--batch".to_owned(),
            "--skip-column-names".to_owned(),
            format!("--execute={sql}"),
        ];
        let cwd = self.exe.parent().unwrap_or(Path::new("."));
        let mut command = spawner.command(&self.exe, &args, cwd);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let output = tokio::time::timeout(CLIENT_TIMEOUT, command.output())
            .await
            .map_err(|_| anyhow::anyhow!("{} did not answer", self.exe.display()))?
            .with_context(|| format!("cannot run {}", self.exe.display()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            anyhow::bail!("mysql.exe: {}", stderr.trim());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    pub async fn databases(&self, spawner: Spawner) -> anyhow::Result<Vec<String>> {
        let output = self.run(spawner, "SHOW DATABASES").await?;
        Ok(database::user_databases(&output))
    }

    pub async fn create_db(&self, spawner: Spawner, name: &str) -> anyhow::Result<()> {
        checked(name)?;
        if self.databases(spawner).await?.iter().any(|db| db == name) {
            return Err(AgentError::DbExists {
                name: name.to_owned(),
            }
            .into());
        }
        self.run(spawner, &format!("CREATE DATABASE `{name}`"))
            .await
            .map(|_| ())
    }

    pub async fn drop_db(&self, spawner: Spawner, name: &str) -> anyhow::Result<()> {
        checked(name)?;
        if !self.databases(spawner).await?.iter().any(|db| db == name) {
            return Err(AgentError::DbNotFound {
                name: name.to_owned(),
            }
            .into());
        }
        self.run(spawner, &format!("DROP DATABASE `{name}`"))
            .await
            .map(|_| ())
    }
}

/// A name that goes between backticks unchanged.
fn checked(name: &str) -> Result<(), AgentError> {
    database::check_name(name).map_err(|problem| AgentError::DbNameInvalid {
        name: name.to_owned(),
        reason: problem.code(),
    })
}

/// The copy an update to `version` makes: `data/mysql/8.4.before-8.4.13.1`.
pub fn copy_before(layout: &Layout, slot: Slot, version: Version) -> PathBuf {
    layout.mysql_data_beside(slot, &format!("before-{version}"))
}

/// The data a rollback from `version` sets aside: `data/mysql/8.4.after-8.4.13.1`.
pub fn set_aside_after(layout: &Layout, slot: Slot, version: Version) -> PathBuf {
    layout.mysql_data_beside(slot, &format!("after-{version}"))
}

/// The data a failed update to `version` left: `data/mysql/8.4.failed-8.4.13.1`.
pub fn set_aside_failed(layout: &Layout, slot: Slot, version: Version) -> PathBuf {
    layout.mysql_data_beside(slot, &format!("failed-{version}"))
}

/// The copies and set-aside folders of `slot` (`before-`, `after-`,
/// `failed-`): what deleting the slot's data also deletes.
pub fn copies(layout: &Layout, slot: Slot) -> Vec<PathBuf> {
    let parent = layout.mysql_data_beside(slot, "x");
    let Some(dir) = parent.parent() else {
        return Vec::new();
    };
    let prefix = format!("{slot}.");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.strip_prefix(&prefix).is_some_and(|rest| {
                    ["before-", "after-", "failed-"]
                        .iter()
                        .any(|kind| rest.starts_with(kind))
                })
            })
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

/// The bytes the files under `dir` take.
pub fn size(dir: &Path) -> std::io::Result<u64> {
    let mut total = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        total += if kind.is_dir() {
            size(&entry.path())?
        } else {
            entry.metadata()?.len()
        };
    }
    Ok(total)
}

/// What a copy of `size` bytes needs: 10% more, for the file system.
pub fn room_for(size: u64) -> u64 {
    size + size / 10
}

/// Copies `from` into `to` through `to.partial`, which a failure deletes.
/// Blocking.
pub fn copy_dir(from: &Path, to: &Path) -> anyhow::Result<()> {
    let mut partial = to.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    remove_if_present(&partial)?;
    if let Err(err) = copy_tree(from, &partial) {
        let _ = remove_if_present(&partial);
        return Err(err).with_context(|| format!("cannot copy {}", from.display()));
    }
    remove_if_present(to)?;
    rename(&partial, to).with_context(|| format!("cannot write {}", to.display()))
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Puts `copy` in place of `data`, whose current content moves to `aside`
/// (or `aside-2`… when that is taken: nothing is deleted). Both are renames
/// on one drive.
pub fn restore(data: &Path, copy: &Path, aside: &Path) -> anyhow::Result<()> {
    if data.exists() {
        let aside = free_name(aside);
        rename(data, &aside).with_context(|| format!("cannot move {} aside", data.display()))?;
    }
    rename(copy, data).with_context(|| format!("cannot restore {}", data.display()))
}

fn free_name(path: &Path) -> PathBuf {
    let mut candidate = path.to_path_buf();
    let mut n = 2;
    while candidate.exists() {
        let mut name = path.as_os_str().to_owned();
        name.push(format!("-{n}"));
        candidate = PathBuf::from(name);
        n += 1;
    }
    candidate
}

/// A folder rename that waits out a scanner holding a file just written
/// or a server just stopped. Blocking.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(err)
                if err.kind() == std::io::ErrorKind::PermissionDenied && tries < RENAME_TRIES =>
            {
                tries += 1;
                std::thread::sleep(RENAME_WAIT);
            }
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ochre-mysql-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_copy_holds_every_file_and_a_restore_swaps_folders() {
        let root = temp("copy");
        let data = root.join("8.4");
        std::fs::create_dir_all(data.join("shop")).unwrap();
        std::fs::write(data.join("ibdata1"), b"12345").unwrap();
        std::fs::write(data.join("shop").join("t.ibd"), b"123").unwrap();
        assert_eq!(size(&data).unwrap(), 8);
        assert_eq!(room_for(1000), 1100);

        let copy = root.join("8.4.before-8.4.13.1");
        copy_dir(&data, &copy).unwrap();
        assert_eq!(
            std::fs::read(copy.join("shop").join("t.ibd")).unwrap(),
            b"123"
        );
        assert!(!root.join("8.4.before-8.4.13.1.partial").exists());

        std::fs::write(data.join("ibdata1"), b"upgraded").unwrap();
        let aside = root.join("8.4.after-8.4.13.1");
        restore(&data, &copy, &aside).unwrap();
        assert_eq!(std::fs::read(data.join("ibdata1")).unwrap(), b"12345");
        assert_eq!(std::fs::read(aside.join("ibdata1")).unwrap(), b"upgraded");
        assert!(!copy.exists());

        // A second restore keeps the first folder it set aside.
        copy_dir(&data, &copy).unwrap();
        restore(&data, &copy, &aside).unwrap();
        assert!(aside.exists());
        assert!(root.join("8.4.after-8.4.13.1-2").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn copies_are_found_by_their_prefix_only() {
        let root = temp("layout");
        let layout = Layout::new(&root);
        let slot: Slot = "8.4".parse().unwrap();
        let version: Version = "8.4.13.1".parse().unwrap();
        for dir in [
            copy_before(&layout, slot, version),
            set_aside_after(&layout, slot, version),
            set_aside_failed(&layout, slot, version),
            layout.mysql_data_beside(slot, "partial"),
            layout.mysql_data_beside("8.0".parse().unwrap(), "before-8.0.46"),
            root.join("data").join("mysql").join("8.4"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let names: Vec<String> = copies(&layout, slot)
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            [
                "8.4.after-8.4.13.1",
                "8.4.before-8.4.13.1",
                "8.4.failed-8.4.13.1"
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names_are_checked_before_they_reach_sql() {
        assert!(checked("shop").is_ok());
        assert!(matches!(
            checked("shop`; DROP DATABASE mysql; --"),
            Err(AgentError::DbNameInvalid {
                reason: "characters",
                ..
            })
        ));
        assert!(matches!(
            checked("mysql"),
            Err(AgentError::DbNameInvalid {
                reason: "system",
                ..
            })
        ));
    }
}
