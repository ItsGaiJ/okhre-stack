// SPDX-License-Identifier: GPL-3.0-or-later

use ochre_proto::client::{Client, ClientError};
use ochre_proto::{Hello, PROTOCOL_VERSION};

/// Connects to the current user's agent as client "cli".
pub async fn connect() -> Result<Client, ClientError> {
    let sid = ochre_platform::pipe::current_user_sid()
        .map_err(|err| ClientError::Connection(err.to_string()))?;
    Client::connect(
        &ochre_proto::pipe_name(&sid),
        Hello {
            protocol: PROTOCOL_VERSION,
            client: "cli".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
    )
    .await
}
