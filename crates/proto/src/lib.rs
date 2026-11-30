// SPDX-License-Identifier: GPL-3.0-or-later

//! Protocol types (requests, responses, events, error codes) exchanged over
//! the `\\.\pipe\ochre-agent` named pipe as newline-delimited JSON.

pub const PIPE_NAME: &str = r"\\.\pipe\ochre-agent";
