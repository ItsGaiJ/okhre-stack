// SPDX-License-Identifier: GPL-3.0-or-later

//! `okhre tls …`: Okhre's local CA. The agent makes it; trusting it is done
//! here, in the current user's root store, where Windows asks the user.

use std::process::ExitCode;

use clap::Subcommand;
use okhre_core::certs;
use okhre_platform::PlatformError;
use okhre_platform::certstore;
use okhre_proto::{Call, ImportMkcert, TlsImported, TlsStatus};

use crate::{Failure, client, output, parse, print_json};

#[derive(Debug, Subcommand)]
pub enum TlsCommand {
    /// Show where the CA is and whether Windows trusts it
    Status {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Trust Okhre's CA for the current Windows user (Windows asks to confirm)
    Trust,
    /// Stop trusting every CA Okhre made (Windows asks to confirm)
    Untrust,
    /// Use mkcert's CA instead of Okhre's own, so certificates trusted today stay trusted
    ImportMkcert {
        /// Replace a CA that already signed certificates; they are issued again
        #[arg(long)]
        replace: bool,
    },
}

pub async fn run(command: TlsCommand) -> Result<ExitCode, Failure> {
    match command {
        TlsCommand::Status { json } => {
            let value = client::connect().await?.call(Call::TlsStatus).await?;
            if json {
                print_json(&value);
            } else {
                let status: TlsStatus = parse(value)?;
                print!("{}", output::tls_status(&status));
            }
            Ok(ExitCode::SUCCESS)
        }
        TlsCommand::Trust => {
            let status = status().await?;
            if !status.ca_exists {
                return Err(Failure::Local(
                    "there is no CA yet: Okhre creates it for the first enabled project with a domain and tls = true".to_owned(),
                ));
            }
            if status.ca_trusted {
                println!("Okhre's CA is already trusted.");
                return Ok(ExitCode::SUCCESS);
            }
            let der = read_ca(&status)?;
            println!("Windows will ask you to confirm installing the certificate.");
            certstore::add_user_root(&der)
                .map_err(|err| store_failure(err, "the CA is not trusted"))?;
            println!("Okhre's CA is trusted by Windows, Edge and Chrome for this user.");
            println!("{}", output::FIREFOX_NOTE);
            Ok(ExitCode::SUCCESS)
        }
        TlsCommand::Untrust => {
            // Works without the agent, so it can run after the root is deleted.
            let status = match client::connect().await {
                Ok(client) => Some(parse::<TlsStatus>(client.call(Call::TlsStatus).await?)?),
                Err(_) => None,
            };
            let own = status
                .as_ref()
                .filter(|s| s.ca_exists && !s.imported_from_mkcert)
                .and_then(|s| read_ca(s).ok());
            let roots = certstore::user_roots().map_err(|err| {
                Failure::Local(format!("cannot read the certificate store: {err}"))
            })?;
            let targets: Vec<_> = roots
                .into_iter()
                .filter(|root| {
                    root.name.starts_with(certs::CA_NAME_PREFIX) || own.as_ref() == Some(&root.der)
                })
                .collect();
            if targets.is_empty() {
                println!("No CA made by Okhre is trusted.");
            }
            for root in &targets {
                println!("Windows will ask you to confirm removing {}.", root.name);
                certstore::remove_user_root(&root.der)
                    .map_err(|err| store_failure(err, "the CA is still trusted"))?;
                println!("Removed {}.", root.name);
            }
            if status.is_some_and(|s| s.imported_from_mkcert) {
                println!(
                    "The CA in use is mkcert's: it stays trusted (mkcert -uninstall removes it)."
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        TlsCommand::ImportMkcert { replace } => {
            let call = Call::TlsImportMkcert(ImportMkcert { replace });
            let imported: TlsImported = parse(client::connect().await?.call(call).await?)?;
            print!("{}", output::tls_imported(&imported));
            Ok(ExitCode::SUCCESS)
        }
    }
}

async fn status() -> Result<TlsStatus, Failure> {
    parse(client::connect().await?.call(Call::TlsStatus).await?)
}

fn read_ca(status: &TlsStatus) -> Result<Vec<u8>, Failure> {
    let text = std::fs::read_to_string(&status.ca_cert)
        .map_err(|err| Failure::Local(format!("cannot read {}: {err}", status.ca_cert)))?;
    certs::pem_to_der(&text)
        .ok_or_else(|| Failure::Local(format!("{} holds no certificate", status.ca_cert)))
}

fn store_failure(err: PlatformError, unchanged: &str) -> Failure {
    match err {
        PlatformError::Cancelled => Failure::Local(format!("cancelled: {unchanged}")),
        err => Failure::Local(format!("the certificate store refused: {err}")),
    }
}
