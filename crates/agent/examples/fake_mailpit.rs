// SPDX-License-Identifier: GPL-3.0-or-later

//! A stand-in for mailpit.exe in the service framework's test
//! (`tests/services.rs`): answers `version`, creates `--database`, listens on
//! `--smtp` and `--listen`, and answers every HTTP request with 200.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::ExitCode;

const VERSION: &str = "1.29.1";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("version") {
        println!("mailpit v{VERSION} compiled with go1.25.5 on windows/amd64");
        return ExitCode::SUCCESS;
    }
    let value = |flag: &str| {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|at| args.get(at + 1))
            .cloned()
    };
    let (Some(smtp), Some(web)) = (value("--smtp"), value("--listen")) else {
        eprintln!("usage: mailpit --smtp ADDRESS --listen ADDRESS --database FILE");
        return ExitCode::from(2);
    };
    if let Some(database) = value("--database")
        && let Err(err) = std::fs::write(&database, b"fake")
    {
        eprintln!("cannot create {database}: {err}");
        return ExitCode::FAILURE;
    }
    let (smtp, web) = match (TcpListener::bind(&smtp), TcpListener::bind(&web)) {
        (Ok(smtp), Ok(web)) => (smtp, web),
        (Err(err), _) | (_, Err(err)) => {
            eprintln!("cannot listen: {err}");
            return ExitCode::FAILURE;
        }
    };
    println!("fake mailpit listening");
    std::thread::spawn(move || {
        for mut stream in smtp.incoming().flatten() {
            let _ = stream.write_all(b"220 fake ESMTP\r\n");
        }
    });
    for mut stream in web.incoming().flatten() {
        let mut request = [0u8; 1024];
        let _ = stream.read(&mut request);
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
    }
    ExitCode::SUCCESS
}
