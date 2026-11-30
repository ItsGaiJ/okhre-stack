// SPDX-License-Identifier: GPL-3.0-or-later

//! Renders the nginx config folder from the templates in `templates/nginx/`.

use std::path::Path;

use minijinja::{AutoEscape, Environment, UndefinedBehavior, context, syntax::SyntaxConfig};

use crate::config::Site;
use crate::layout::{Layout, forward_slashes};

const NGINX_CONF: &str = include_str!("../../../templates/nginx/nginx.conf.j2");
const UPSTREAM_CONF: &str = include_str!("../../../templates/nginx/upstream.conf.j2");
const SITE_CONF: &str = include_str!("../../../templates/nginx/site.conf.j2");

#[derive(Debug, thiserror::Error)]
#[error("cannot render {template}: {source}")]
pub struct RenderError {
    template: &'static str,
    source: minijinja::Error,
}

/// A PHP pool as nginx sees it: an upstream named after its group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    pub name: String,
    pub ports: Vec<u16>,
}

/// One file of the rendered config folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfFile {
    /// Forward-slash path relative to the config folder, e.g. `sites/spike.conf`.
    pub rel: String,
    pub text: String,
}

pub fn render(
    layout: &Layout,
    nginx_dir: &Path,
    http_port: u16,
    upstreams: &[Upstream],
    sites: &[Site],
) -> Result<Vec<ConfFile>, RenderError> {
    let env = environment()?;
    let root = forward_slashes(layout.root());
    let root = root.trim_end_matches('/');
    let nginx_dir = forward_slashes(nginx_dir);
    let nginx_dir = nginx_dir.trim_end_matches('/');

    let mut files = vec![ConfFile {
        rel: "nginx.conf".to_owned(),
        text: render_one(
            &env,
            "nginx.conf",
            context! { root, nginx_dir, http_port, has_sites => !sites.is_empty() },
        )?,
    }];
    for upstream in upstreams {
        files.push(ConfFile {
            rel: format!("upstreams/{}.conf", upstream.name),
            text: render_one(
                &env,
                "upstream.conf",
                context! { name => &upstream.name, ports => &upstream.ports },
            )?,
        });
    }
    for site in sites {
        files.push(ConfFile {
            rel: format!("sites/{}.conf", site.name),
            text: render_one(
                &env,
                "site.conf",
                context! {
                    http_port,
                    nginx_dir,
                    domain => &site.domain,
                    root => forward_slashes(&layout.resolve(&site.root)),
                    upstream => site.php.php_group(),
                },
            )?,
        });
    }
    Ok(files)
}

fn environment() -> Result<Environment<'static>, RenderError> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_auto_escape_callback(|_| AutoEscape::None);
    let syntax = SyntaxConfig::builder()
        .trim_blocks(true)
        .lstrip_blocks(true)
        .build()
        .map_err(|source| RenderError {
            template: "syntax",
            source,
        })?;
    env.set_syntax(syntax);
    for (name, source) in [
        ("nginx.conf", NGINX_CONF),
        ("upstream.conf", UPSTREAM_CONF),
        ("site.conf", SITE_CONF),
    ] {
        env.add_template(name, source)
            .map_err(|source| RenderError {
                template: name,
                source,
            })?;
    }
    Ok(env)
}

fn render_one(
    env: &Environment<'_>,
    template: &'static str,
    ctx: minijinja::Value,
) -> Result<String, RenderError> {
    env.get_template(template)
        .and_then(|t| t.render(ctx))
        .map_err(|source| RenderError { template, source })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::version::Slot;
    use std::path::PathBuf;

    fn site() -> Site {
        Site {
            name: "spike".to_owned(),
            root: PathBuf::from(r"E:\www\spike"),
            domain: "localhost".to_owned(),
            php: Slot { major: 8, minor: 4 },
        }
    }

    fn upstream() -> Upstream {
        Upstream {
            name: "php84".to_owned(),
            ports: vec![15840, 15841, 25842],
        }
    }

    fn render_spike() -> Vec<ConfFile> {
        render(
            &Layout::new(r"D:\ochre dev"),
            Path::new(r"D:\ochre dev\bin\nginx\1.30.8"),
            15080,
            &[upstream()],
            &[site()],
        )
        .unwrap()
    }

    fn file<'a>(files: &'a [ConfFile], rel: &str) -> &'a str {
        &files.iter().find(|f| f.rel == rel).unwrap().text
    }

    #[test]
    fn renders_one_file_per_upstream_and_site() {
        let rels: Vec<_> = render_spike().into_iter().map(|f| f.rel).collect();
        assert_eq!(
            rels,
            ["nginx.conf", "upstreams/php84.conf", "sites/spike.conf"]
        );
    }

    #[test]
    fn main_conf_uses_root_paths_and_relative_includes() {
        let files = render_spike();
        let conf = file(&files, "nginx.conf");
        assert!(conf.contains(r#"pid        "D:/ochre dev/run/nginx.pid";"#));
        assert!(conf.contains(r#"include       "D:/ochre dev/bin/nginx/1.30.8/conf/mime.types";"#));
        assert!(conf.contains(r#"scgi_temp_path         "D:/ochre dev/temp/nginx/scgi";"#));
        assert!(conf.contains("include  upstreams/*.conf;"));
        assert!(conf.contains("include  sites/*.conf;"));
        assert!(
            !conf.contains("listen"),
            "no fallback server when sites exist"
        );
        assert!(!conf.contains('\\'));
    }

    #[test]
    fn upstream_lists_every_member_on_loopback() {
        let files = render_spike();
        let conf = file(&files, "upstreams/php84.conf");
        assert!(conf.contains("upstream php84 {\n    least_conn;\n"));
        for port in [15840, 15841, 25842] {
            assert!(conf.contains(&format!(
                "    server  127.0.0.1:{port}  max_fails=1  fail_timeout=2s;\n"
            )));
        }
    }

    #[test]
    fn site_points_at_its_pool() {
        let files = render_spike();
        let conf = file(&files, "sites/spike.conf");
        assert!(conf.contains("listen  127.0.0.1:15080;"));
        assert!(conf.contains("server_name  localhost;"));
        assert!(conf.contains(r#"root   "E:/www/spike";"#));
        assert!(conf.contains("fastcgi_pass   php84;"));
        assert!(conf.contains(r#"include  "D:/ochre dev/bin/nginx/1.30.8/conf/fastcgi_params";"#));
        assert!(conf.contains("$document_root$fastcgi_script_name;"));
    }

    #[test]
    fn without_sites_a_fallback_server_holds_the_port() {
        let files = render(
            &Layout::new("D:/r"),
            Path::new("D:/r/bin/nginx"),
            80,
            &[],
            &[],
        )
        .unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].text.contains("listen  127.0.0.1:80;"));
    }
}
