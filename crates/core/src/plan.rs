// SPDX-License-Identifier: GPL-3.0-or-later

//! Turns the config into concrete [`ServiceSpec`]s and command lines.

use crate::config::{NginxConfig, PhpPool};
use crate::layout::{Layout, forward_slashes};
use crate::service::{ServiceKind, ServiceSpec};
use crate::version::Slot;

pub const NGINX: &str = "nginx";

pub fn php_member_name(slot: Slot, instance: u8) -> String {
    format!("{}-{instance}", slot.php_group())
}

pub fn php_cgi_exe(layout: &Layout, pool: &PhpPool) -> std::path::PathBuf {
    layout.resolve(&pool.path).join("php-cgi.exe")
}

pub fn php_member_spec(layout: &Layout, pool: &PhpPool, instance: u8, port: u16) -> ServiceSpec {
    let php_dir = layout.resolve(&pool.path);
    ServiceSpec {
        name: php_member_name(pool.slot, instance),
        group: Some(pool.slot.php_group()),
        kind: ServiceKind::PhpCgi,
        exe: php_dir.join("php-cgi.exe"),
        args: vec![
            "-b".to_owned(),
            format!("127.0.0.1:{port}"),
            "-c".to_owned(),
            layout.php_ini(pool.slot).to_string_lossy().into_owned(),
        ],
        env: vec![
            (
                "PHP_FCGI_MAX_REQUESTS".to_owned(),
                pool.max_requests.to_string(),
            ),
            (
                "PHPRC".to_owned(),
                layout.php_etc_dir(pool.slot).to_string_lossy().into_owned(),
            ),
        ],
        cwd: php_dir,
        port,
        log_file: layout.php_log_file(pool.slot, instance),
    }
}

pub fn nginx_exe(layout: &Layout, nginx: &NginxConfig) -> std::path::PathBuf {
    layout.resolve(&nginx.path).join("nginx.exe")
}

/// `-p <root>/ -e logs/nginx/error.log -c etc/nginx/nginx.conf`, shared by
/// start, `-t`, `-s reload` and `-s quit` so they all address the same instance.
/// `-e` keeps nginx from creating `<root>/logs/error.log` before it reads the config.
pub fn nginx_base_args(layout: &Layout) -> Vec<String> {
    let prefix = format!("{}/", forward_slashes(layout.root()).trim_end_matches('/'));
    vec![
        "-p".to_owned(),
        prefix,
        "-e".to_owned(),
        Layout::NGINX_ERROR_LOG_REL.to_owned(),
        "-c".to_owned(),
        Layout::NGINX_CONF_REL.to_owned(),
    ]
}

pub fn nginx_signal_args(layout: &Layout, signal: &str) -> Vec<String> {
    let mut args = nginx_base_args(layout);
    args.extend(["-s".to_owned(), signal.to_owned()]);
    args
}

pub fn nginx_spec(layout: &Layout, nginx: &NginxConfig, port: u16) -> ServiceSpec {
    ServiceSpec {
        name: NGINX.to_owned(),
        group: None,
        kind: ServiceKind::Nginx,
        exe: nginx_exe(layout, nginx),
        args: nginx_base_args(layout),
        env: Vec::new(),
        cwd: layout.root().to_path_buf(),
        port,
        log_file: layout.nginx_log_file(),
    }
}

/// Minimal nginx.conf for the Task 1 supervision spike: one server that answers
/// on `http_port`. Task 2 replaces it with the minijinja templates.
pub fn bootstrap_nginx_conf(layout: &Layout, http_port: u16) -> String {
    let root = forward_slashes(layout.root());
    let root = root.trim_end_matches('/');
    format!(
        r#"worker_processes  1;
pid  "{root}/run/nginx.pid";
events {{ worker_connections 1024; }}
http {{
    access_log  "{root}/logs/nginx/access.log";
    client_body_temp_path  "{root}/temp/nginx/body";
    fastcgi_temp_path      "{root}/temp/nginx/fastcgi";
    proxy_temp_path        "{root}/temp/nginx/proxy";
    uwsgi_temp_path        "{root}/temp/nginx/uwsgi";
    scgi_temp_path         "{root}/temp/nginx/scgi";
    server {{
        listen  127.0.0.1:{http_port};
        server_name  localhost;
        location / {{ return 200 "ochre-stack\n"; }}
    }}
}}
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn layout() -> Layout {
        Layout::new(r"D:\ochre dev")
    }

    fn pool() -> PhpPool {
        PhpPool {
            slot: Slot { major: 8, minor: 4 },
            path: PathBuf::from("bin/php/8.4.27"),
            instances: 3,
            max_requests: 500,
        }
    }

    #[test]
    fn php_member_spec_matches_the_spec() {
        let spec = php_member_spec(&layout(), &pool(), 2, 15841);
        assert_eq!(spec.name, "php84-2");
        assert_eq!(spec.group.as_deref(), Some("php84"));
        assert_eq!(spec.kind, ServiceKind::PhpCgi);
        assert_eq!(
            forward_slashes(&spec.exe),
            "D:/ochre dev/bin/php/8.4.27/php-cgi.exe"
        );
        assert_eq!(spec.args[..2], ["-b", "127.0.0.1:15841"]);
        assert_eq!(spec.args[2], "-c");
        assert_eq!(
            forward_slashes(std::path::Path::new(&spec.args[3])),
            "D:/ochre dev/etc/php/8.4/php.ini"
        );
        assert!(
            spec.env
                .contains(&("PHP_FCGI_MAX_REQUESTS".into(), "500".into()))
        );
        assert!(
            spec.env
                .iter()
                .any(|(k, v)| k == "PHPRC" && v.ends_with("8.4"))
        );
        assert_eq!(spec.port, 15841);
        assert_eq!(
            forward_slashes(&spec.log_file),
            "D:/ochre dev/logs/php84/2.log"
        );
    }

    #[test]
    fn nginx_args_share_prefix_and_config() {
        let args = nginx_signal_args(&layout(), "quit");
        assert_eq!(
            args,
            [
                "-p",
                "D:/ochre dev/",
                "-e",
                "logs/nginx/error.log",
                "-c",
                "etc/nginx/nginx.conf",
                "-s",
                "quit"
            ]
        );
        assert_eq!(nginx_base_args(&Layout::new("D:/"))[1], "D:/");
    }

    #[test]
    fn nginx_spec_uses_base_args() {
        let nginx = NginxConfig {
            path: PathBuf::from("bin/nginx/1.28.0"),
            http_port: 80,
        };
        let spec = nginx_spec(&layout(), &nginx, 15080);
        assert_eq!(spec.name, "nginx");
        assert_eq!(spec.args, nginx_base_args(&layout()));
        assert_eq!(
            forward_slashes(&spec.exe),
            "D:/ochre dev/bin/nginx/1.28.0/nginx.exe"
        );
        assert_eq!(spec.port, 15080);
    }

    #[test]
    fn bootstrap_conf_listens_on_loopback_only() {
        let conf = bootstrap_nginx_conf(&layout(), 15080);
        assert!(conf.contains("listen  127.0.0.1:15080;"));
        assert!(conf.contains(r#"pid  "D:/ochre dev/run/nginx.pid";"#));
        assert!(!conf.contains(r"D:\"));
    }
}
