// SPDX-License-Identifier: GPL-3.0-or-later

//! A minimal pipe client for the live tests.

// Each test crate uses a different part of this module.
#![allow(dead_code)]

use std::time::Duration;

use ochre_proto::{
    Call, Event, Hello, Outcome, PROTOCOL_VERSION, Request, RequestId, ServerMessage,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

const ERROR_PIPE_BUSY: i32 = 231;

pub fn pipe_name() -> String {
    let sid = ochre_platform::pipe::current_user_sid().expect("read the current user's SID");
    ochre_proto::pipe_name(&sid)
}

pub struct Client {
    lines: Lines<BufReader<ReadHalf<NamedPipeClient>>>,
    write: WriteHalf<NamedPipeClient>,
    next_id: RequestId,
    /// Events read while waiting for a response, oldest first.
    pub events: Vec<Event>,
}

impl Client {
    /// Opens the pipe without saying hello.
    pub async fn open() -> Client {
        let name = pipe_name();
        let pipe = loop {
            match ClientOptions::new().open(&name) {
                Ok(pipe) => break pipe,
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(err) => panic!("cannot open {name}: {err} (is the agent running?)"),
            }
        };
        let (read, write) = tokio::io::split(pipe);
        Client {
            lines: BufReader::new(read).lines(),
            write,
            next_id: 1,
            events: Vec::new(),
        }
    }

    /// Waits up to `timeout` for an agent that is starting to serve, then
    /// completes the handshake.
    pub async fn connect_when_up(client: &str, timeout: Duration) -> Client {
        let name = pipe_name();
        let started = std::time::Instant::now();
        while ClientOptions::new().open(&name).is_err() {
            assert!(
                started.elapsed() < timeout,
                "the agent did not serve {name} in time"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Client::connect(client).await
    }

    /// Opens the pipe and completes the handshake.
    pub async fn connect(client: &str) -> Client {
        let mut this = Client::open().await;
        let hello = Call::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            client: client.to_owned(),
            version: "test".to_owned(),
        });
        let outcome = this.call(hello).await;
        assert!(matches!(outcome, Outcome::Result(_)), "{outcome:?}");
        this
    }

    pub async fn send_line(&mut self, line: &str) {
        self.write
            .write_all(format!("{line}\n").as_bytes())
            .await
            .expect("write to the pipe");
    }

    /// The next message, or None when the agent closed the connection.
    pub async fn read(&mut self) -> Option<ServerMessage> {
        let line = self.lines.next_line().await.ok().flatten()?;
        Some(ServerMessage::parse(&line).expect("agent sent valid JSON"))
    }

    pub async fn call(&mut self, call: Call) -> Outcome {
        let id = self.next_id;
        self.next_id += 1;
        self.send_line(&Request::new(id, call).to_line()).await;
        loop {
            match self.read().await.expect("agent closed the connection") {
                ServerMessage::Response(response) if response.id == Some(id) => {
                    return response.outcome;
                }
                ServerMessage::Response(other) => panic!("unexpected response {other:?}"),
                ServerMessage::Event(event) => self.events.push(event),
            }
        }
    }

    /// The next event, from those already read or from the pipe.
    pub async fn next_event(&mut self, timeout: Duration) -> Option<Event> {
        if !self.events.is_empty() {
            return Some(self.events.remove(0));
        }
        match tokio::time::timeout(timeout, self.read()).await {
            Ok(Some(ServerMessage::Event(event))) => Some(event),
            Ok(Some(ServerMessage::Response(response))) => panic!("unexpected {response:?}"),
            Ok(None) | Err(_) => None,
        }
    }
}
