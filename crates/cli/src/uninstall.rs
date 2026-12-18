// SPDX-License-Identifier: GPL-3.0-or-later

//! `okhre uninstall`: takes back what Okhre put outside its root, after one
//! question. Nothing in the root is deleted.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use okhre_core::layout::agent_root;
use okhre_core::uninstall::SharedProject;
use okhre_proto::client::ClientError;
use okhre_proto::uninstall::{self, AgentPipe, Found, Item, Kept, Outcome, Problem};
use okhre_proto::{Call, ErrorCode, ShimInfo};

use crate::{Failure, STOP_TIMEOUT, client, hosts, output, parse};

pub async fn run(yes: bool, explicit: Option<PathBuf>) -> Result<ExitCode, Failure> {
    let programs = std::env::current_exe()
        .map_err(|err| Failure::Local(format!("cannot locate okhre.exe: {err}")))?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| Failure::Local("okhre.exe has no folder".to_owned()))?;
    let explicit = explicit
        .map(std::path::absolute)
        .transpose()
        .map_err(|err| Failure::Local(err.to_string()))?;
    let own_root = || match &explicit {
        Some(root) => Ok(root.clone()),
        None => agent_root(None, &programs).map_err(|err| Failure::Local(err.to_string())),
    };
    let (root, agent) = match client::connect().await {
        Ok(client) => {
            let info: ShimInfo = parse(client.call(Call::ShimStatus).await?)?;
            let running = PathBuf::from(info.root);
            match &explicit {
                Some(root) if !same_folder(root, &running) => (root.clone(), false),
                _ => (running, true),
            }
        }
        Err(ClientError::NotRunning) => (own_root()?, false),
        Err(ClientError::Agent(body)) if body.code == ErrorCode::ProtocolMismatch => {
            (own_root()?, true)
        }
        Err(err) => return Err(err.into()),
    };
    let found =
        uninstall::find(&root, &programs, agent).map_err(|err| Failure::Local(err.to_string()))?;

    if found.items.is_empty() {
        println!(
            "Okhre has nothing to take back outside {}.",
            windows_path(&root)
        );
        print!("{}", ending(&found, &root));
        return Ok(ExitCode::SUCCESS);
    }
    print!("{}", plan(&found, &root));
    if !yes && !confirmed("Remove them? [y/N] ") {
        println!("Nothing was removed.");
        return Ok(ExitCode::FAILURE);
    }

    let pipe = AgentPipe {
        name: client::pipe()?,
        hello: client::hello(),
        timeout: STOP_TIMEOUT,
    };
    let mut left = Vec::new();
    for item in &found.items {
        if let Some(prompt) = windows_asks(item) {
            println!("{prompt}");
        }
        let outcome = uninstall::remove(item, &root, &programs, &pipe).await;
        println!("{}", result(item, &outcome));
        if outcome != Outcome::Done {
            left.push(item);
        }
    }
    if !left.is_empty() {
        println!("\nLeft:");
        for item in &left {
            println!("  - {}: {}", label(item), command(item));
        }
    }
    print!("{}", ending(&found, &root));
    Ok(if left.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Windows paths: case and the separator's direction do not matter.
fn same_folder(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| {
        path.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    plain(a) == plain(b)
}

/// True only for an answer that starts with y; no answer is no.
fn confirmed(question: &str) -> bool {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err() {
        return false;
    }
    answer.trim().to_ascii_lowercase().starts_with('y')
}

fn plan(found: &Found, root: &Path) -> String {
    let mut text = format!(
        "Okhre will take back what it put outside {}:\n",
        windows_path(root)
    );
    for item in &found.items {
        text.push_str(&format!("  - {}", label(item)));
        match item {
            Item::Hosts => text.push_str(" (Windows asks for admin rights)"),
            Item::Ca { .. } => text.push_str(" (Windows asks to confirm)"),
            _ => {}
        }
        text.push('\n');
    }
    if !found.kept.is_empty() {
        text.push_str("It leaves, since this folder did not write them:\n");
        for kept in &found.kept {
            text.push_str(&format!("  - {}\n", kept_label(kept)));
        }
    }
    text
}

fn label(item: &Item) -> String {
    match item {
        Item::Shim { entry } => format!("{entry} in your Path"),
        Item::Autostart => "Start with Windows".to_owned(),
        Item::Hosts => "Okhre's block in the hosts file".to_owned(),
        Item::Ca { name, .. } => format!("{name} in your trusted certificates"),
        Item::Settings { file } => format!("the window's settings, {}", file.display()),
        Item::Agent => "the agent, with its services".to_owned(),
    }
}

fn kept_label(kept: &Kept) -> String {
    match kept {
        Kept::Autostart { command } => format!("Start with Windows, which runs {command}"),
        Kept::Ca { name } => format!(
            "{name}, the CA in use, which Okhre did not make (mkcert -uninstall removes mkcert's)"
        ),
    }
}

fn windows_asks(item: &Item) -> Option<String> {
    match item {
        Item::Hosts => {
            Some("Windows will ask for admin rights to update the hosts file.".to_owned())
        }
        Item::Ca { name, .. } => Some(format!("Windows will ask you to confirm removing {name}.")),
        _ => None,
    }
}

fn result(item: &Item, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Done => match item {
            Item::Agent => "Agent stopped.".to_owned(),
            item => format!("Removed {}.", label(item)),
        },
        Outcome::Cancelled => format!("Cancelled: {} stays.", label(item)),
        Outcome::Failed(problem) => format!(
            "Could not remove {}: {}",
            label(item),
            problem_text(problem)
        ),
    }
}

fn problem_text(problem: &Problem) -> String {
    match problem {
        Problem::Helper(code) => output::describe(&hosts::helper_body(*code)),
        Problem::AgentTooOld(protocol) => output::older_agent(*protocol),
        Problem::Other(text) => text.clone(),
    }
}

/// What removes the item later, without the agent where it can.
fn command(item: &Item) -> &'static str {
    match item {
        Item::Hosts => "okhre uninstall (asks for admin rights)",
        Item::Ca { .. } => "okhre tls untrust",
        Item::Settings { .. } => "okhre gui reset",
        Item::Agent => "okhre agent stop",
        Item::Shim { .. } | Item::Autostart => "okhre uninstall",
    }
}

/// The projects' own files, and the root left for the user to delete.
fn ending(found: &Found, root: &Path) -> String {
    let mut text = String::new();
    if !found.projects.is_empty() {
        text.push_str("\nThese projects keep their .okhre.toml, which belongs to them:\n");
        let width = found
            .projects
            .iter()
            .map(|project| project.id.len())
            .max()
            .unwrap_or(0);
        for SharedProject { id, folder } in &found.projects {
            text.push_str(&format!("  {id:width$}  {}\n", windows_path(folder)));
        }
    }
    let data = root.join("data");
    text.push_str(&format!(
        "\nNothing in {} was deleted. You can delete that folder now; the databases are in {}.\n",
        windows_path(root),
        windows_path(&data)
    ));
    text
}

fn windows_path(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_folder_ignores_case_separators_and_a_last_backslash() {
        assert!(same_folder(Path::new(r"C:\Okhre"), Path::new(r"c:/okhre/")));
        assert!(!same_folder(
            Path::new(r"C:\Okhre"),
            Path::new(r"C:\Okhre test")
        ));
    }

    fn found() -> Found {
        Found {
            items: vec![
                Item::Shim {
                    entry: r"D:\Okhre\bin\shim".to_owned(),
                },
                Item::Hosts,
                Item::Ca {
                    name: "Okhre Stack Local Development CA (me@pc)".to_owned(),
                    der: Vec::new(),
                },
                Item::Agent,
            ],
            kept: vec![Kept::Autostart {
                command: r#""E:\Other\okhre-gui.exe" --tray"#.to_owned(),
            }],
            projects: vec![SharedProject {
                id: "shop".to_owned(),
                folder: PathBuf::from("D:/sites/shop"),
            }],
        }
    }

    #[test]
    fn the_plan_lists_what_goes_and_what_stays() {
        assert_eq!(
            plan(&found(), Path::new("D:/Okhre")),
            "Okhre will take back what it put outside D:\\Okhre:\n\
             \x20 - D:\\Okhre\\bin\\shim in your Path\n\
             \x20 - Okhre's block in the hosts file (Windows asks for admin rights)\n\
             \x20 - Okhre Stack Local Development CA (me@pc) in your trusted certificates (Windows asks to confirm)\n\
             \x20 - the agent, with its services\n\
             It leaves, since this folder did not write them:\n\
             \x20 - Start with Windows, which runs \"E:\\Other\\okhre-gui.exe\" --tray\n"
        );
    }

    #[test]
    fn the_ending_names_the_projects_and_the_data() {
        assert_eq!(
            ending(&found(), Path::new("D:/Okhre")),
            "\nThese projects keep their .okhre.toml, which belongs to them:\n\
             \x20 shop  D:\\sites\\shop\n\
             \nNothing in D:\\Okhre was deleted. You can delete that folder now; the databases are in D:\\Okhre\\data.\n"
        );
    }

    #[test]
    fn a_refused_item_says_it_stays() {
        assert_eq!(
            result(&Item::Hosts, &Outcome::Cancelled),
            "Cancelled: Okhre's block in the hosts file stays."
        );
        assert_eq!(result(&Item::Agent, &Outcome::Done), "Agent stopped.");
        assert_eq!(
            command(&Item::Hosts),
            "okhre uninstall (asks for admin rights)"
        );
    }
}
