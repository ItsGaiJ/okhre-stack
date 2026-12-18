// SPDX-License-Identifier: GPL-3.0-or-later

//! `okhre-shim.exe`, copied by the agent to `<root>\bin\shim\php.exe` and
//! `composer.exe`. Run as `php`, it runs the PHP version the current folder
//! asks for (see `okhre_core::shim`) with that version's php.ini and
//! conf.d; as `composer`, the same PHP with the Composer it can run. The
//! arguments, the console and the exit code are the child's. It never
//! calls the agent.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use okhre_core::shim::Root;

enum Program {
    Php,
    Composer,
}

fn main() {
    let code = match run() {
        Ok(code) => code,
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "okhre: {message}");
            1
        }
    };
    std::process::exit(code);
}

fn run() -> Result<i32, String> {
    let exe = std::env::current_exe().map_err(|err| format!("cannot find this program: {err}"))?;
    let name = exe
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let program = match name.as_str() {
        "php" => Program::Php,
        "composer" => Program::Composer,
        _ => {
            return Err(format!(
                "{} is copied by the agent as php.exe and composer.exe into <root>\\bin\\shim\\; run those",
                exe.display()
            ));
        }
    };
    let root = root_of(&exe)?;
    let root = Root::load(&root).map_err(|err| err.to_string())?;
    let folder =
        std::env::current_dir().map_err(|err| format!("cannot read the current folder: {err}"))?;
    let choice = root.choose_php(&folder).map_err(|err| err.to_string())?;
    let php = root.php_run(choice.slot).map_err(|err| err.to_string())?;

    let mut command = Command::new(&php.exe);
    if let Some(ini) = &php.ini {
        command.arg("-c").arg(ini);
    }
    match &php.scan_dir {
        Some(dir) => command.env("PHP_INI_SCAN_DIR", dir),
        None => command.env_remove("PHP_INI_SCAN_DIR"),
    };
    if let Program::Composer = program {
        let composer = root
            .composer_for(php.version)
            .map_err(|err| err.to_string())?;
        command.arg(&composer.phar);
    }
    command.args(std::env::args_os().skip(1).collect::<Vec<OsString>>());

    #[cfg(windows)]
    okhre_platform::env::leave_interrupts_to_child().map_err(|err| err.to_string())?;
    let status = command
        .status()
        .map_err(|err| format!("cannot run {}: {err}", php.exe.display()))?;
    Ok(status.code().unwrap_or(1))
}

/// `<root>\bin\shim\php.exe`: two folders above the shim's own.
fn root_of(exe: &Path) -> Result<PathBuf, String> {
    exe.parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{} is not in <root>\\bin\\shim\\", exe.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_is_two_folders_up() {
        assert_eq!(
            root_of(Path::new(r"D:\okhre-dev\bin\shim\php.exe")).unwrap(),
            PathBuf::from(r"D:\okhre-dev")
        );
        assert!(root_of(Path::new("php.exe")).is_err());
    }
}
