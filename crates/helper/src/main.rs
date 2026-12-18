// SPDX-License-Identifier: GPL-3.0-or-later

//! `okhre-helper.exe`, the only code Okhre runs elevated. It rewrites the
//! `# BEGIN okhre` … `# END okhre` block of the hosts file and nothing else,
//! and opens no network connection. The CLI or the GUI starts it through
//! the UAC prompt when the user asks; the agent never does.
//!
//! `okhre-helper hosts --root <root>` writes the domains of
//! `<root>/run/hosts.wanted`; `--clear` removes the block. The exit codes are
//! in `okhre_core::hosts::exit`.

use std::process::ExitCode;

const USAGE: &str = "usage: okhre-helper hosts --root <root> [--clear]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("okhre-helper {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let code = match parse(&args) {
        Some(command) => run(&command),
        None => {
            eprintln!("{USAGE}");
            okhre_core::hosts::exit::USAGE
        }
    };
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

struct Hosts {
    root: std::path::PathBuf,
    clear: bool,
}

fn parse(args: &[String]) -> Option<Hosts> {
    let mut args = args.iter();
    if args.next()? != "hosts" {
        return None;
    }
    let mut root = None;
    let mut clear = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => root = Some(std::path::PathBuf::from(args.next()?)),
            "--clear" => clear = true,
            _ => return None,
        }
    }
    let root = root.filter(|root| root.is_absolute())?;
    Some(Hosts { root, clear })
}

#[cfg(windows)]
fn run(command: &Hosts) -> i32 {
    use okhre_core::hosts::{self, HostsError, exit};
    use okhre_core::layout::Layout;

    let layout = Layout::new(&command.root);
    let domains = if command.clear {
        Vec::new()
    } else {
        let Ok(text) = std::fs::read_to_string(layout.hosts_wanted()) else {
            return exit::WANTED_UNREADABLE;
        };
        match hosts::parse_wanted(&text) {
            Ok(domains) => domains,
            Err(HostsError::DomainInvalid(_)) => return exit::DOMAIN_INVALID,
            Err(_) => return exit::WANTED_UNREADABLE,
        }
    };
    let Ok(path) = okhre_platform::system::hosts_file() else {
        return exit::HOSTS_UNREADABLE;
    };
    let Ok(text) = std::fs::read(&path) else {
        return exit::HOSTS_UNREADABLE;
    };
    let Ok(new) = hosts::rewrite(&text, &domains) else {
        return exit::BLOCK_MALFORMED;
    };
    if new != text {
        if backup(&layout.hosts_backup(), &text).is_err() {
            return exit::BACKUP_FAILED;
        }
        if write_in_place(&path, &new).is_err() {
            return exit::WRITE_FAILED;
        }
    }
    flush_dns()
}

#[cfg(not(windows))]
fn run(_: &Hosts) -> i32 {
    eprintln!("okhre-helper only runs on Windows");
    1
}

/// The root belongs to the user, who runs unelevated: a link planted at the
/// backup's name must not send this elevated write elsewhere. The old backup
/// (or a link in its place) is removed, and the new file is created without
/// following a reparse point.
#[cfg(windows)]
fn backup(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    match std::fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?
        .write_all(bytes)
}

/// Written in place, not through a temp file and a rename, so the hosts file
/// keeps its ACL. A read-only flag is lifted for the write and put back.
// On Windows `set_readonly(false)` only clears the read-only attribute; the
// lint is about Unix, where it would make the file world-writable.
#[allow(clippy::permissions_set_readonly_false)]
#[cfg(windows)]
fn write_in_place(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    let mut permissions = std::fs::metadata(path)?.permissions();
    let read_only = permissions.readonly();
    if read_only {
        permissions.set_readonly(false);
        std::fs::set_permissions(path, permissions.clone())?;
    }
    let written = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        });
    if read_only {
        permissions.set_readonly(true);
        let _ = std::fs::set_permissions(path, permissions);
    }
    written
}

#[cfg(windows)]
fn flush_dns() -> i32 {
    use okhre_core::hosts::exit;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let Ok(dir) = okhre_platform::system::system_dir() else {
        return exit::FLUSH_FAILED;
    };
    let status = std::process::Command::new(dir.join("ipconfig.exe"))
        .arg("/flushdns")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    match status {
        Ok(status) if status.success() => exit::OK,
        _ => exit::FLUSH_FAILED,
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn parses_only_the_hosts_command_with_an_absolute_root() {
        let sync = parse(&args(&["hosts", "--root", r"D:\okhre dev"])).unwrap();
        assert_eq!(sync.root, std::path::Path::new(r"D:\okhre dev"));
        assert!(!sync.clear);
        assert!(
            parse(&args(&["hosts", "--clear", "--root", r"D:\o"]))
                .unwrap()
                .clear
        );
        for bad in [
            &[][..],
            &["hosts"],
            &["hosts", "--root"],
            &["hosts", "--root", r"relative\root"],
            &["hosts", "--root", r"D:\o", "--evil"],
            &["defender", "--root", r"D:\o"],
        ] {
            assert!(parse(&args(bad)).is_none(), "{bad:?}");
        }
    }
}
