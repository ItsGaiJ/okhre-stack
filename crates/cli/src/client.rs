// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::Duration;

use ochre_proto::{
    Call, ErrorBody, Event, Hello, Outcome, PROTOCOL_VERSION, Request, RequestId, ServerMessage,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_PIPE_BUSY: i32 = 231;
/// Every pipe instance busy for this long means something is wrong.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum ClientError {
    /// No agent of this user is listening.
    NotRunning,
    /// The agent answered with an error code.
    Agent(ErrorBody),
    /// The pipe broke or carried something unexpected.
    Connection(String),
}

pub struct Client {
    lines: Lines<BufReader<ReadHalf<NamedPipeClient>>>,
    write: WriteHalf<NamedPipeClient>,
    next_id: RequestId,
    /// Events that arrived while waiting for a response.
    pending: Vec<Event>,
}

impl Client {
    pub async fn connect() -> Result<Client, ClientError> {
        let sid = ochre_platform::pipe::current_user_sid()
            .map_err(|err| ClientError::Connection(err.to_string()))?;
        let name = ochre_proto::pipe_name(&sid);
        let started = tokio::time::Instant::now();
        let pipe = loop {
            match ClientOptions::new().open(&name) {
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
                Err(err) => return Err(ClientError::Connection(format!("{name}: {err}"))),
            }
        };
        let (read, write) = tokio::io::split(pipe);
        let mut client = Client {
            lines: BufReader::new(read).lines(),
            write,
            next_id: 0,
            pending: Vec::new(),
        };
        client
            .call(Call::Hello(Hello {
                protocol: PROTOCOL_VERSION,
                client: "cli".to_owned(),
                version: env!("CARGO_PKG_VERSION").to_owned(),
            }))
            .await?;
        Ok(client)
    }

    pub async fn call(&mut self, call: Call) -> Result<Value, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        let mut line = Request::new(id, call).to_line();
        line.push('\n');
        self.write
            .write_all(line.as_bytes())
            .await
            .map_err(|err| ClientError::Connection(err.to_string()))?;
        loop {
            match self.read().await? {
                None => {
                    return Err(ClientError::Connection(
                        "the agent closed the connection".to_owned(),
                    ));
                }
                Some(ServerMessage::Event(event)) => self.pending.push(event),
                Some(ServerMessage::Response(response)) if response.id == Some(id) => {
                    return match response.outcome {
                        Outcome::Result(value) => Ok(value),
                        Outcome::Error(error) => Err(ClientError::Agent(error)),
                    };
                }
                Some(ServerMessage::Response(response)) => {
                    return Err(ClientError::Connection(format!(
                        "unexpected response {response:?}"
                    )));
                }
            }
        }
    }

    /// The next event; None once the agent closes the connection.
    pub async fn next_event(&mut self) -> Result<Option<Event>, ClientError> {
        if !self.pending.is_empty() {
            return Ok(Some(self.pending.remove(0)));
        }
        loop {
            match self.read().await? {
                None => return Ok(None),
                Some(ServerMessage::Event(event)) => return Ok(Some(event)),
                Some(ServerMessage::Response(_)) => {}
            }
        }
    }

    /// Waits until the agent closes the connection.
    pub async fn closed(&mut self) {
        while let Ok(Some(_)) = self.read().await {}
    }

    async fn read(&mut self) -> Result<Option<ServerMessage>, ClientError> {
        let Some(line) = self
            .lines
            .next_line()
            .await
            .map_err(|err| ClientError::Connection(err.to_string()))?
        else {
            return Ok(None);
        };
        ServerMessage::parse(&line)
            .map(Some)
            .map_err(|err| ClientError::Connection(format!("bad message from the agent: {err}")))
    }
}
