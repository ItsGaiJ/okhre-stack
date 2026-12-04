// SPDX-License-Identifier: GPL-3.0-or-later

//! The lines a Laravel project's `.env` needs for Redis, Mailpit and RustFS,
//! built from the service's port so the CLI and the window print the same.
//! MySQL's are in [`crate::database::env_lines`].

use crate::plan::{RUSTFS_ACCESS_KEY, RUSTFS_SECRET_KEY};

pub fn redis(port: u16) -> Vec<String> {
    vec![
        "REDIS_HOST=127.0.0.1".to_owned(),
        format!("REDIS_PORT={port}"),
        "REDIS_PASSWORD=null".to_owned(),
    ]
}

/// `smtp_port`: Mailpit's SMTP port, not its web UI.
pub fn mailpit(smtp_port: u16) -> Vec<String> {
    vec![
        "MAIL_MAILER=smtp".to_owned(),
        "MAIL_HOST=127.0.0.1".to_owned(),
        format!("MAIL_PORT={smtp_port}"),
    ]
}

/// `port`: RustFS's S3 API, not its console.
pub fn rustfs(port: u16) -> Vec<String> {
    vec![
        format!("AWS_ENDPOINT=http://127.0.0.1:{port}"),
        "AWS_USE_PATH_STYLE_ENDPOINT=true".to_owned(),
        format!("AWS_ACCESS_KEY_ID={RUSTFS_ACCESS_KEY}"),
        format!("AWS_SECRET_ACCESS_KEY={RUSTFS_SECRET_KEY}"),
        "AWS_DEFAULT_REGION=us-east-1".to_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_service_gives_its_port() {
        assert_eq!(
            redis(15379),
            [
                "REDIS_HOST=127.0.0.1",
                "REDIS_PORT=15379",
                "REDIS_PASSWORD=null"
            ]
        );
        assert_eq!(
            mailpit(11025),
            ["MAIL_MAILER=smtp", "MAIL_HOST=127.0.0.1", "MAIL_PORT=11025"]
        );
        assert_eq!(
            rustfs(15090),
            [
                "AWS_ENDPOINT=http://127.0.0.1:15090",
                "AWS_USE_PATH_STYLE_ENDPOINT=true",
                "AWS_ACCESS_KEY_ID=rustfsadmin",
                "AWS_SECRET_ACCESS_KEY=rustfsadmin",
                "AWS_DEFAULT_REGION=us-east-1",
            ]
        );
    }
}
