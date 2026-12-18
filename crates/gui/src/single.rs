// SPDX-License-Identifier: GPL-3.0-or-later

//! One window per user: the first GUI holds `\\.\pipe\okhre-gui-<user SID>`;
//! a later one asks it, through that pipe, to come to the front, and exits.
//! `okhre-gui --quit` asks it to quit instead (the installer, before it
//! replaces the programs).

use std::time::Duration;

use okhre_platform::launch::ProcessWatch;
use okhre_platform::pipe::{PipeAcl, current_user_sid, process_user_sid, server_process_id};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use tokio::runtime::Runtime;

const SHOW: &str = "show";
const SHOWN: &str = "shown";
const QUIT: &str = "quit";
const QUITTING: &str = "quitting";
/// The window saves its settings and takes its tray icon away first.
const EXIT_TIMEOUT: Duration = Duration::from_secs(10);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(3);
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);
const ERROR_PIPE_BUSY: i32 = 231;

pub enum Claim {
    /// This GUI is the first: it serves the pipe once its window exists.
    Held(Holder),
    /// The open window was asked to come to the front.
    Shown,
    /// Neither: the pipe could not be made or answered. The window opens anyway.
    Alone,
}

pub struct Holder {
    runtime: Runtime,
    first: NamedPipeServer,
    acl: PipeAcl,
    name: String,
}

pub fn claim() -> Claim {
    match try_claim() {
        Ok(claim) => claim,
        Err(err) => {
            tracing::warn!("cannot check for an open window: {err}");
            Claim::Alone
        }
    }
}

fn try_claim() -> anyhow::Result<Claim> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let sid = current_user_sid()?;
    let name = pipe_name(&sid);
    let acl = PipeAcl::current_user_only(&sid)?;
    // Twice: the window that held the pipe may have closed in between.
    for _ in 0..2 {
        let created = {
            let _entered = runtime.enter();
            acl.create(options().first_pipe_instance(true), &name)
        };
        match created {
            Ok(first) => {
                return Ok(Claim::Held(Holder {
                    runtime,
                    first,
                    acl,
                    name,
                }));
            }
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {}
            Err(err) => return Err(err.into()),
        }
        match runtime.block_on(ask_to_show(&name, &sid)) {
            Ok(()) => return Ok(Claim::Shown),
            Err(err) => tracing::info!("no open window answered: {err}"),
        }
    }
    Ok(Claim::Alone)
}

fn pipe_name(sid: &str) -> String {
    format!(
        r"\\.\pipe\{}-{sid}",
        okhre_proto::instance_name("okhre-gui")
    )
}

/// Asks the open window to quit and waits until its process has exited.
/// False when no window is open.
pub fn quit_open_window() -> anyhow::Result<bool> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let sid = current_user_sid()?;
    let name = pipe_name(&sid);
    let watch = runtime.block_on(async {
        let pipe = match open(&name).await {
            Ok(pipe) => pipe,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(anyhow::Error::from(err)),
        };
        // Opened before asking, so the ID cannot be reused meanwhile.
        let watch = ProcessWatch::open(server_process_id(&pipe)?)?;
        ask(pipe, &sid, QUIT, QUITTING).await?;
        Ok(Some(watch))
    })?;
    match watch {
        None => Ok(false),
        Some(None) => Ok(true),
        Some(Some(watch)) => {
            anyhow::ensure!(
                watch.wait(EXIT_TIMEOUT)?,
                "the window did not quit within {} s",
                EXIT_TIMEOUT.as_secs()
            );
            Ok(true)
        }
    }
}

fn options() -> ServerOptions {
    let mut options = ServerOptions::new();
    options.reject_remote_clients(true);
    options
}

async fn ask_to_show(name: &str, sid: &str) -> anyhow::Result<()> {
    ask(open(name).await?, sid, SHOW, SHOWN).await
}

async fn open(name: &str) -> std::io::Result<NamedPipeClient> {
    let started = tokio::time::Instant::now();
    loop {
        match ClientOptions::new().open(name) {
            Ok(pipe) => return Ok(pipe),
            Err(err)
                if err.raw_os_error() == Some(ERROR_PIPE_BUSY)
                    && started.elapsed() < BUSY_TIMEOUT =>
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(err) => return Err(err),
        }
    }
}

async fn ask(
    pipe: NamedPipeClient,
    sid: &str,
    request: &str,
    expected: &str,
) -> anyhow::Result<()> {
    // Another user could have taken the name first (pipe squatting).
    let owner = process_user_sid(server_process_id(&pipe)?)?;
    anyhow::ensure!(owner == sid, "the pipe is served by another user");
    let (read, mut write) = tokio::io::split(pipe);
    write.write_all(format!("{request}\n").as_bytes()).await?;
    let mut answer = String::new();
    tokio::time::timeout(ANSWER_TIMEOUT, BufReader::new(read).read_line(&mut answer)).await??;
    anyhow::ensure!(answer.trim() == expected, "unexpected answer {answer:?}");
    Ok(())
}

impl Holder {
    /// Answers later GUIs on a thread of its own: `show` or `quit` runs for
    /// each, as asked.
    pub fn serve(
        self,
        show: impl Fn() + Send + 'static,
        quit: impl Fn() + Send + 'static,
    ) -> std::io::Result<()> {
        let Holder {
            runtime,
            first,
            acl,
            name,
        } = self;
        std::thread::Builder::new()
            .name("okhre-gui-pipe".to_owned())
            .spawn(move || {
                runtime.block_on(async move {
                    let mut listening = first;
                    loop {
                        if listening.connect().await.is_ok() {
                            answer(listening, &show, &quit).await;
                        }
                        listening = loop {
                            match acl.create(&options(), &name) {
                                Ok(pipe) => break pipe,
                                Err(err) => {
                                    tracing::warn!("cannot create a pipe instance: {err}");
                                    tokio::time::sleep(Duration::from_secs(1)).await;
                                }
                            }
                        };
                    }
                });
            })?;
        Ok(())
    }
}

async fn answer(pipe: NamedPipeServer, show: &impl Fn(), quit: &impl Fn()) {
    let (read, mut write) = tokio::io::split(pipe);
    let mut line = String::new();
    let read =
        tokio::time::timeout(ANSWER_TIMEOUT, BufReader::new(read).read_line(&mut line)).await;
    if !matches!(read, Ok(Ok(_))) {
        return;
    }
    match line.trim() {
        SHOW => {
            show();
            let _ = write.write_all(format!("{SHOWN}\n").as_bytes()).await;
        }
        // Answered first: the process may be gone soon after.
        QUIT => {
            let _ = write.write_all(format!("{QUITTING}\n").as_bytes()).await;
            quit();
        }
        _ => {}
    }
}
