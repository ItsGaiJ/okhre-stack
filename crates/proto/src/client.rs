// SPDX-License-Identifier: GPL-3.0-or-later

//! Pipe client shared by the CLI and the GUI. A reader task routes each
//! response to the call waiting for it and queues events, so calls can be made
//! while events stream in.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::{mpsc, oneshot};

use crate::{
    Call, ErrorBody, Event, Hello, HelloResult, Outcome, Request, RequestId, ServerMessage,
};

const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_PIPE_BUSY: i32 = 231;
/// Every pipe instance busy for this long means something is wrong.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, thiserror::Error)]
pub enum ClientError {
    #[error("the agent is not running")]
    NotRunning,
    /// The pipe is served by a process of another Windows user, who could have
    /// created our pipe name before our agent started (pipe squatting).
    #[error("the agent's pipe is served by a process of another user")]
    NotOurs,
    #[error("the agent answered {0:?}")]
    Agent(ErrorBody),
    #[error("{0}")]
    Connection(String),
}

type Waiters = Mutex<HashMap<RequestId, oneshot::Sender<Outcome>>>;

/// Sends calls. Cheap to clone; every clone shares the connection.
#[derive(Clone)]
pub struct Caller {
    write: Arc<tokio::sync::Mutex<WriteHalf<NamedPipeClient>>>,
    waiters: Arc<Waiters>,
    next_id: Arc<AtomicU64>,
}

pub struct Client {
    caller: Caller,
    events: mpsc::UnboundedReceiver<Event>,
    hello: HelloResult,
    server_pid: Option<u32>,
}

impl Client {
    /// Opens the pipe and does the `hello` handshake.
    pub async fn connect(pipe_name: &str, hello: Hello) -> Result<Client, ClientError> {
        let started = tokio::time::Instant::now();
        let pipe = loop {
            match ClientOptions::new().open(pipe_name) {
                Ok(pipe) => break pipe,
                Err(err) if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND) => {
                    return Err(ClientError::NotRunning);
                }
                Err(err)
                    if err.raw_os_error() == Some(ERROR_PIPE_BUSY)
                        && started.elapsed() < BUSY_TIMEOUT =>
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(err) => return Err(ClientError::Connection(format!("{pipe_name}: {err}"))),
            }
        };
        let server_pid = ochre_platform::pipe::server_process_id(&pipe).ok();
        if !served_by_us(server_pid) {
            return Err(ClientError::NotOurs);
        }
        let (read, write) = tokio::io::split(pipe);
        let waiters = Arc::new(Waiters::default());
        let (events_tx, events) = mpsc::unbounded_channel();
        tokio::spawn(read_loop(read, Arc::clone(&waiters), events_tx));
        let caller = Caller {
            write: Arc::new(tokio::sync::Mutex::new(write)),
            waiters,
            next_id: Arc::new(AtomicU64::new(0)),
        };
        let value = caller.call(Call::Hello(hello)).await?;
        let hello = serde_json::from_value(value)
            .map_err(|err| ClientError::Connection(format!("unexpected hello answer: {err}")))?;
        Ok(Client {
            caller,
            events,
            hello,
            server_pid,
        })
    }

    pub fn hello(&self) -> &HelloResult {
        &self.hello
    }

    /// The agent's process ID, as Windows reports it for the pipe.
    pub fn server_pid(&self) -> Option<u32> {
        self.server_pid
    }

    pub fn caller(&self) -> Caller {
        self.caller.clone()
    }

    pub async fn call(&self, call: Call) -> Result<Value, ClientError> {
        self.caller.call(call).await
    }

    /// The next event; None once the connection is closed.
    pub async fn next_event(&mut self) -> Option<Event> {
        self.events.recv().await
    }

    /// Waits until the agent closes the connection.
    pub async fn closed(&mut self) {
        while self.events.recv().await.is_some() {}
    }
}

/// Anything that cannot be checked counts as not ours.
fn served_by_us(server_pid: Option<u32>) -> bool {
    let Some(pid) = server_pid else {
        return false;
    };
    match (
        ochre_platform::pipe::process_user_sid(pid),
        ochre_platform::pipe::current_user_sid(),
    ) {
        (Ok(owner), Ok(us)) => owner == us,
        _ => false,
    }
}

impl Caller {
    pub async fn call(&self, call: Call) -> Result<Value, ClientError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.waiters).insert(id, tx);
        let mut line = Request::new(id, call).to_line();
        line.push('\n');
        let written = self.write.lock().await.write_all(line.as_bytes()).await;
        if let Err(err) = written {
            lock(&self.waiters).remove(&id);
            return Err(ClientError::Connection(err.to_string()));
        }
        match rx.await {
            Ok(Outcome::Result(value)) => Ok(value),
            Ok(Outcome::Error(error)) => Err(ClientError::Agent(error)),
            Err(_) => Err(ClientError::Connection(
                "the agent closed the connection".to_owned(),
            )),
        }
    }
}

/// Ends, dropping every waiter and the event sender, when the pipe closes or
/// carries something unreadable.
async fn read_loop(
    read: ReadHalf<NamedPipeClient>,
    waiters: Arc<Waiters>,
    events: mpsc::UnboundedSender<Event>,
) {
    let mut lines = BufReader::new(read).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        match ServerMessage::parse(&line) {
            Ok(ServerMessage::Event(event)) => {
                // The receiver may be gone while calls are still made.
                let _ = events.send(event);
            }
            Ok(ServerMessage::Response(response)) => {
                let Some(id) = response.id else { break };
                if let Some(waiter) = lock(&waiters).remove(&id) {
                    let _ = waiter.send(response.outcome);
                }
            }
            Err(_) => break,
        }
    }
    lock(&waiters).clear();
}

fn lock(
    waiters: &Waiters,
) -> std::sync::MutexGuard<'_, HashMap<RequestId, oneshot::Sender<Outcome>>> {
    waiters.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_processes_count_as_the_agent() {
        assert!(served_by_us(Some(std::process::id())));
        // PID 4 is the System process, owned by another account.
        assert!(!served_by_us(Some(4)));
        assert!(!served_by_us(None));
    }
}
