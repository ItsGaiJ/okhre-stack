// SPDX-License-Identifier: GPL-3.0-or-later

//! What a project or a client needs to reach a service, as labelled values
//! that suit any framework, for `okhre … env` and the window. Each label is
//! a snake_case code the CLI and the window turn into words.

use crate::plan::{RUSTFS_ACCESS_KEY, RUSTFS_SECRET_KEY};

/// A label code and its value; an empty value means there is none, as for
/// MySQL's and Redis's password.
pub type Detail = (&'static str, String);

pub fn mysql(port: u16, database: &str) -> Vec<Detail> {
    vec![
        ("host", "127.0.0.1".to_owned()),
        ("port", port.to_string()),
        ("database", database.to_owned()),
        ("username", "root".to_owned()),
        ("password", String::new()),
        ("url", format!("mysql://root@127.0.0.1:{port}/{database}")),
    ]
}

pub fn redis(port: u16) -> Vec<Detail> {
    vec![
        ("host", "127.0.0.1".to_owned()),
        ("port", port.to_string()),
        ("password", String::new()),
        ("url", format!("redis://127.0.0.1:{port}")),
    ]
}

/// `smtp_port`: Mailpit's SMTP port, not its web UI.
pub fn mailpit(smtp_port: u16) -> Vec<Detail> {
    vec![
        ("host", "127.0.0.1".to_owned()),
        ("smtp_port", smtp_port.to_string()),
        ("url", format!("smtp://127.0.0.1:{smtp_port}")),
    ]
}

/// `port`: RustFS's S3 API, not its console.
pub fn rustfs(port: u16) -> Vec<Detail> {
    vec![
        ("endpoint", format!("http://127.0.0.1:{port}")),
        ("access_key", RUSTFS_ACCESS_KEY.to_owned()),
        ("secret_key", RUSTFS_SECRET_KEY.to_owned()),
        ("region", "us-east-1".to_owned()),
        ("path_style", "true".to_owned()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(details: &[Detail]) -> Vec<(&str, &str)> {
        details
            .iter()
            .map(|(label, value)| (*label, value.as_str()))
            .collect()
    }

    #[test]
    fn each_service_gives_its_port() {
        assert_eq!(
            pairs(&mysql(15306, "shop")),
            [
                ("host", "127.0.0.1"),
                ("port", "15306"),
                ("database", "shop"),
                ("username", "root"),
                ("password", ""),
                ("url", "mysql://root@127.0.0.1:15306/shop"),
            ]
        );
        assert_eq!(
            pairs(&redis(15379)),
            [
                ("host", "127.0.0.1"),
                ("port", "15379"),
                ("password", ""),
                ("url", "redis://127.0.0.1:15379"),
            ]
        );
        assert_eq!(
            pairs(&mailpit(11025)),
            [
                ("host", "127.0.0.1"),
                ("smtp_port", "11025"),
                ("url", "smtp://127.0.0.1:11025"),
            ]
        );
        assert_eq!(
            pairs(&rustfs(15090)),
            [
                ("endpoint", "http://127.0.0.1:15090"),
                ("access_key", "rustfsadmin"),
                ("secret_key", "rustfsadmin"),
                ("region", "us-east-1"),
                ("path_style", "true"),
            ]
        );
    }
}
