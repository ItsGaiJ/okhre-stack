// SPDX-License-Identifier: GPL-3.0-or-later

//! The database clients the databases panel opens, found where their
//! installers put them, as `okhre db open` finds them.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Stdio;

use okhre_core::database::DbClient;
use okhre_platform::programs::{self, Base};

fn find(client: DbClient) -> Option<PathBuf> {
    let usual: Vec<(Base, &str)> = client
        .folders()
        .iter()
        .flat_map(|folder| [(Base::ProgramFiles, *folder), (Base::LocalAppData, *folder)])
        .collect();
    programs::find(client.exe(), &usual)
}

/// The names of the clients installed, in `DbClient::ALL`'s order.
pub fn clients_found() -> Vec<String> {
    DbClient::ALL
        .into_iter()
        .filter(|client| find(*client).is_some())
        .map(|client| client.name().to_owned())
        .collect()
}

/// Starts the client named `client` on `database`; why it could not, if so.
pub fn open(client: &str, port: u16, database: &str) -> Result<(), String> {
    let Some(client) = DbClient::ALL
        .into_iter()
        .find(|known| known.name() == client)
    else {
        return Err(format!("{client} is not a database client Okhre knows"));
    };
    let exe = find(client).ok_or_else(|| format!("{} is not installed", client.name()))?;
    let mut command = std::process::Command::new(&exe);
    for arg in client.args(port, database) {
        command.raw_arg(arg);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|err| format!("{}: {err}", exe.display()))
}
