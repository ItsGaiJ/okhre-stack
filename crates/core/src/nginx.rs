// SPDX-License-Identifier: GPL-3.0-or-later

//! Renders the nginx config folder from the templates in `templates/nginx/`
//! and the user's presets in `etc/templates/`.

use std::path::Path;

use minijinja::{AutoEscape, Environment, UndefinedBehavior, Value, context, syntax::SyntaxConfig};

use crate::certs;
use crate::layout::{Layout, forward_slashes};
use crate::project::Project;

const NGINX_CONF: &str = include_str!("../../../templates/nginx/nginx.conf.j2");
const UPSTREAM_CONF: &str = include_str!("../../../templates/nginx/upstream.conf.j2");

/// Pieces the presets include; user presets may include them too.
const PARTIALS: [(&str, &str); 5] = [
    (
        "ochre/listen.j2",
        include_str!("../../../templates/nginx/ochre/listen.j2"),
    ),
    (
        "ochre/locations.j2",
        include_str!("../../../templates/nginx/ochre/locations.j2"),
    ),
    (
        "ochre/php.j2",
        include_str!("../../../templates/nginx/ochre/php.j2"),
    ),
    (
        "ochre/server.j2",
        include_str!("../../../templates/nginx/ochre/server.j2"),
    ),
    (
        "ochre/redirect.j2",
        include_str!("../../../templates/nginx/ochre/redirect.j2"),
    ),
];

const PRESETS: [(&str, &str); 7] = [
    (
        "laravel",
        include_str!("../../../templates/nginx/presets/laravel.conf.j2"),
    ),
    (
        "symfony",
        include_str!("../../../templates/nginx/presets/symfony.conf.j2"),
    ),
    (
        "wordpress",
        include_str!("../../../templates/nginx/presets/wordpress.conf.j2"),
    ),
    (
        "php",
        include_str!("../../../templates/nginx/presets/php.conf.j2"),
    ),
    (
        "static",
        include_str!("../../../templates/nginx/presets/static.conf.j2"),
    ),
    (
        "proxy",
        include_str!("../../../templates/nginx/presets/proxy.conf.j2"),
    ),
    (
        "custom",
        include_str!("../../../templates/nginx/presets/custom.conf.j2"),
    ),
];

#[derive(Debug, thiserror::Error)]
#[error("cannot render {template}: {source}")]
pub struct RenderError {
    pub template: String,
    source: minijinja::Error,
}

impl RenderError {
    /// minijinja's own message, with the line when it has one.
    pub fn detail(&self) -> String {
        match self.source.line() {
            Some(line) => format!("line {line}: {}", self.source),
            None => self.source.to_string(),
        }
    }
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
    /// Forward-slash path relative to the config folder, e.g. `projects/shop.conf`.
    pub rel: String,
    pub text: String,
}

/// A preset from `etc/templates/<name>.conf.j2`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserPreset {
    pub name: String,
    pub source: String,
}

/// Which of `etc/projects/<id>.d/{server,locations,php}.conf` exist.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Snippets {
    pub server: bool,
    pub locations: bool,
    pub php: bool,
}

/// The ports nginx listens on for domains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub http: u16,
    /// None while no enabled project uses TLS.
    pub https: Option<u16>,
}

/// An enabled project to serve.
#[derive(Debug, Clone, Copy)]
pub struct Served<'a> {
    pub project: &'a Project,
    pub snippets: Snippets,
    /// The text of `etc/projects/<id>.nginx.conf` when the project is ejected.
    pub ejected: Option<&'a str>,
}

pub struct Renderer<'a> {
    env: Environment<'a>,
    root: String,
    nginx_dir: String,
    layout: &'a Layout,
    ports: Ports,
}

impl<'a> Renderer<'a> {
    pub fn new(
        layout: &'a Layout,
        nginx_dir: &Path,
        ports: Ports,
        user_presets: &'a [UserPreset],
    ) -> Result<Self, RenderError> {
        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Strict);
        env.set_auto_escape_callback(|_| AutoEscape::None);
        let syntax = SyntaxConfig::builder()
            .trim_blocks(true)
            .lstrip_blocks(true)
            // Each partial ends with its own newline.
            .keep_trailing_newline(true)
            .build()
            .map_err(|source| RenderError {
                template: "syntax".to_owned(),
                source,
            })?;
        env.set_syntax(syntax);
        let built_in = [("nginx.conf", NGINX_CONF), ("upstream.conf", UPSTREAM_CONF)]
            .into_iter()
            .chain(PARTIALS)
            .chain(PRESETS.map(|(name, source)| (name, source)));
        for (name, source) in built_in {
            env.add_template(name, source)
                .map_err(|source| RenderError {
                    template: name.to_owned(),
                    source,
                })?;
        }
        // Added last, so a user preset named like a built-in one replaces it.
        for preset in user_presets {
            env.add_template(&preset.name, &preset.source)
                .map_err(|source| RenderError {
                    template: format!("etc/templates/{}.conf.j2", preset.name),
                    source,
                })?;
        }
        let root = forward_slashes(layout.root())
            .trim_end_matches('/')
            .to_owned();
        let nginx_dir = forward_slashes(nginx_dir).trim_end_matches('/').to_owned();
        Ok(Renderer {
            env,
            root,
            nginx_dir,
            layout,
            ports,
        })
    }

    /// The whole config folder.
    pub fn render(
        &self,
        upstreams: &[Upstream],
        projects: &[Served<'_>],
    ) -> Result<Vec<ConfFile>, RenderError> {
        let mut files = vec![ConfFile {
            rel: "nginx.conf".to_owned(),
            text: self.render_one(
                "nginx.conf",
                context! {
                    root => &self.root,
                    nginx_dir => &self.nginx_dir,
                    http_port => self.ports.http,
                    https_port => self.ports.https,
                },
            )?,
        }];
        for upstream in upstreams {
            files.push(ConfFile {
                rel: format!("upstreams/{}.conf", upstream.name),
                text: self.render_one(
                    "upstream.conf",
                    context! { name => &upstream.name, ports => &upstream.ports },
                )?,
            });
        }
        for served in projects {
            let text = match served.ejected {
                Some(text) => text.to_owned(),
                None => format!(
                    "# Generated by Ochre Stack from the {} preset; edits are overwritten.\n{}",
                    served.project.preset,
                    self.render_project(served.project, served.snippets)?
                ),
            };
            files.push(ConfFile {
                rel: format!("projects/{}.conf", served.project.id),
                text,
            });
        }
        Ok(files)
    }

    /// One project's server blocks from its preset.
    pub fn render_project(
        &self,
        project: &Project,
        snippets: Snippets,
    ) -> Result<String, RenderError> {
        let address = |port: u16| format!("127.0.0.1:{port}");
        let plain = |port: u16, server_name: String| {
            context! { address => address(port), server_name, ssl => false }
        };
        let mut listeners = Vec::new();
        if let Some(port) = project.local_port {
            listeners.push(plain(port, String::new()));
        }
        let https = self
            .ports
            .https
            .filter(|_| certs::wants_certificate(project));
        // With HTTPS, the domains' plain address only redirects to it.
        if !project.domains.is_empty() && https.is_none() {
            listeners.push(plain(self.ports.http, project.domains.join(" ")));
        }
        if let Some(port) = https {
            listeners.push(context! {
                address => address(port),
                server_name => project.domains.join(" "),
                ssl => true,
                certificate => forward_slashes(&self.layout.site_cert(&project.id)),
                certificate_key => forward_slashes(&self.layout.site_key(&project.id)),
            });
        }
        let snippet = |present: bool, file: &str| -> Option<String> {
            present
                .then(|| forward_slashes(&self.layout.project_snippets_dir(&project.id).join(file)))
        };
        // Only validated values: the name and group never reach the config.
        let record = context! {
            id => &project.id,
            preset => &project.preset,
            path => &project.path,
            docroot => &project.docroot,
            php => project.php.map(|slot| slot.to_string()),
            domains => &project.domains,
            tls => project.tls,
            local_port => project.local_port,
            proxy_port => project.proxy_port,
        };
        let mut conf = self.render_one(
            &project.preset,
            context! {
                root => &self.root,
                nginx_dir => &self.nginx_dir,
                http_port => self.ports.http,
                https_port => self.ports.https,
                project => record,
                docroot => project.docroot_path(),
                upstream => project.php.map(|slot| slot.php_group()),
                listeners => Value::from(listeners),
                snippets => context! {
                    server => snippet(snippets.server, "server.conf"),
                    locations => snippet(snippets.locations, "locations.conf"),
                    php => snippet(snippets.php, "php.conf"),
                },
            },
        )?;
        if let Some(port) = https {
            conf.push('\n');
            conf.push_str(&self.render_one(
                "ochre/redirect.j2",
                context! {
                    address => address(self.ports.http),
                    server_name => project.domains.join(" "),
                    https_port => (port != 443).then_some(port),
                },
            )?);
        }
        Ok(conf)
    }

    fn render_one(&self, template: &str, ctx: Value) -> Result<String, RenderError> {
        self.env
            .get_template(template)
            .and_then(|t| t.render(ctx))
            .map_err(|source| RenderError {
                template: template.to_owned(),
                source,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::version::Slot;

    fn shop() -> Project {
        Project {
            id: "shop".to_owned(),
            name: "Shop".to_owned(),
            group: None,
            path: "E:/www/my shop".to_owned(),
            preset: "laravel".to_owned(),
            docroot: "public".to_owned(),
            php: Some(Slot { major: 8, minor: 4 }),
            domains: vec!["shop.test".to_owned(), "admin.shop.test".to_owned()],
            tls: true,
            enabled: true,
            local_port: Some(15100),
            proxy_port: None,
            ejected: false,
        }
    }

    fn upstream() -> Upstream {
        Upstream {
            name: "php84".to_owned(),
            ports: vec![15840, 15841, 25842],
        }
    }

    fn layout() -> Layout {
        Layout::new(r"D:\ochre dev")
    }

    const NO_TLS: Ports = Ports {
        http: 15080,
        https: None,
    };

    fn renderer<'a>(layout: &'a Layout, presets: &'a [UserPreset]) -> Renderer<'a> {
        renderer_with(layout, presets, NO_TLS)
    }

    fn renderer_with<'a>(
        layout: &'a Layout,
        presets: &'a [UserPreset],
        ports: Ports,
    ) -> Renderer<'a> {
        Renderer::new(
            layout,
            Path::new(r"D:\ochre dev\bin\nginx\1.30.8"),
            ports,
            presets,
        )
        .unwrap()
    }

    fn served(project: &Project) -> Served<'_> {
        Served {
            project,
            snippets: Snippets::default(),
            ejected: None,
        }
    }

    fn file<'a>(files: &'a [ConfFile], rel: &str) -> &'a str {
        &files.iter().find(|f| f.rel == rel).unwrap().text
    }

    #[test]
    fn renders_one_file_per_upstream_and_project() {
        let layout = layout();
        let shop = shop();
        let files = renderer(&layout, &[])
            .render(&[upstream()], &[served(&shop)])
            .unwrap();
        let rels: Vec<_> = files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(
            rels,
            ["nginx.conf", "upstreams/php84.conf", "projects/shop.conf"]
        );
    }

    #[test]
    fn main_conf_uses_root_paths_and_relative_includes() {
        let layout = layout();
        let files = renderer(&layout, &[]).render(&[], &[]).unwrap();
        let conf = file(&files, "nginx.conf");
        assert!(conf.starts_with("# Generated by Ochre Stack"));
        assert!(conf.contains(r#"pid        "D:/ochre dev/run/nginx.pid";"#));
        assert!(conf.contains(r#"include       "D:/ochre dev/bin/nginx/1.30.8/conf/mime.types";"#));
        assert!(conf.contains(r#"scgi_temp_path         "D:/ochre dev/temp/nginx/scgi";"#));
        assert!(conf.contains("include  upstreams/*.conf;"));
        assert!(conf.contains("include  projects/*.conf;"));
        assert!(conf.contains("listen  127.0.0.1:15080  default_server;\n        return  404;"));
        assert!(!conf.contains("ssl"));
        assert!(!conf.contains('\\'));

        let tls = Ports {
            http: 80,
            https: Some(443),
        };
        let files = renderer_with(&layout, &[], tls).render(&[], &[]).unwrap();
        assert!(file(&files, "nginx.conf").contains(
            "        listen  127.0.0.1:443  ssl  default_server;\n        ssl_reject_handshake  on;\n"
        ));
    }

    #[test]
    fn tls_projects_get_an_https_server_with_their_certificate() {
        let layout = layout();
        let tls = Ports {
            http: 80,
            https: Some(15443),
        };
        let renderer = renderer_with(&layout, &[], tls);
        let shop = shop();
        let conf = renderer.render_project(&shop, Snippets::default()).unwrap();
        assert_eq!(conf.matches("server {").count(), 3);
        assert!(conf.ends_with(
            "\nserver {
    listen  127.0.0.1:80;
    server_name  shop.test admin.shop.test;
    return  302  https://$host:15443$request_uri;
}
"
        ));
        let on_443 = renderer_with(
            &layout,
            &[],
            Ports {
                http: 80,
                https: Some(443),
            },
        )
        .render_project(&shop, Snippets::default())
        .unwrap();
        assert!(on_443.contains("    return  302  https://$host$request_uri;\n"));
        assert!(conf.contains(
            "server {
    listen  127.0.0.1:15443 ssl;
    server_name  shop.test admin.shop.test;
    ssl_certificate      \"D:/ochre dev/certs/sites/shop.crt\";
    ssl_certificate_key  \"D:/ochre dev/certs/sites/shop.key\";
    root   \"E:/www/my shop/public\";
"
        ));

        let mut plain = shop.clone();
        plain.tls = false;
        let conf = renderer
            .render_project(&plain, Snippets::default())
            .unwrap();
        assert_eq!(conf.matches("server {").count(), 2);
        assert!(!conf.contains("ssl"));

        let mut local_only = shop.clone();
        local_only.domains.clear();
        let conf = renderer
            .render_project(&local_only, Snippets::default())
            .unwrap();
        assert_eq!(conf.matches("server {").count(), 1);

        for (name, _) in PRESETS {
            let mut project = shop.clone();
            project.preset = name.to_owned();
            project.proxy_port = Some(5173);
            let conf = renderer
                .render_project(&project, Snippets::default())
                .unwrap();
            assert_eq!(conf.matches(" ssl;").count(), 1, "{name}");
        }
    }

    #[test]
    fn upstream_lists_every_member_on_loopback() {
        let layout = layout();
        let files = renderer(&layout, &[]).render(&[upstream()], &[]).unwrap();
        let conf = file(&files, "upstreams/php84.conf");
        assert!(conf.contains("upstream php84 {\n    least_conn;\n"));
        for port in [15840, 15841, 25842] {
            assert!(conf.contains(&format!(
                "    server  127.0.0.1:{port}  max_fails=1  fail_timeout=2s;\n"
            )));
        }
    }

    #[test]
    fn laravel_has_a_server_per_listener() {
        let layout = layout();
        let shop = shop();
        let conf = renderer(&layout, &[])
            .render_project(&shop, Snippets::default())
            .unwrap();
        let expected_server = |listen: &str| {
            format!(
                "server {{
{listen}    root   \"E:/www/my shop/public\";
    index  index.php;

    location / {{
        try_files  $uri $uri/ /index.php?$query_string;
    }}

    location ~ \\.php$ {{
        include  \"D:/ochre dev/bin/nginx/1.30.8/conf/fastcgi_params\";
        fastcgi_param  SCRIPT_FILENAME  $document_root$fastcgi_script_name;
        fastcgi_pass   php84;
        fastcgi_next_upstream  error timeout;
        fastcgi_read_timeout   30s;
    }}
}}
"
            )
        };
        let expected = format!(
            "{}\n{}",
            expected_server("    listen  127.0.0.1:15100;\n"),
            expected_server(
                "    listen  127.0.0.1:15080;\n    server_name  shop.test admin.shop.test;\n"
            )
        );
        assert_eq!(conf, expected);
    }

    #[test]
    fn snippets_are_included_by_absolute_path() {
        let layout = layout();
        let mut shop = shop();
        shop.domains.clear();
        let all = Snippets {
            server: true,
            locations: true,
            php: true,
        };
        let conf = renderer(&layout, &[]).render_project(&shop, all).unwrap();
        let dir = "D:/ochre dev/etc/projects/shop.d";
        assert!(conf.contains(&format!(
            "    }}\n    include  \"{dir}/locations.conf\";\n\n    location ~"
        )));
        assert!(conf.contains(&format!(
            "        fastcgi_read_timeout   30s;\n        include  \"{dir}/php.conf\";\n    }}\n"
        )));
        assert!(conf.ends_with(&format!("    include  \"{dir}/server.conf\";\n}}\n")));
    }

    #[test]
    fn every_built_in_preset_renders() {
        let layout = layout();
        let renderer = renderer(&layout, &[]);
        for (name, _) in PRESETS {
            let mut project = shop();
            project.preset = name.to_owned();
            project.proxy_port = Some(5173);
            let conf = renderer
                .render_project(&project, Snippets::default())
                .unwrap();
            assert_eq!(conf.matches("server {").count(), 2, "{name}");
            assert!(!conf.contains("\n\n\n"), "{name}:\n{conf}");
            assert_eq!(
                conf.contains("fastcgi_pass"),
                ["laravel", "symfony", "wordpress", "php"].contains(&name),
                "{name}"
            );
        }
        let mut proxy = shop();
        proxy.preset = "proxy".to_owned();
        proxy.php = None;
        proxy.proxy_port = Some(5173);
        let conf = renderer
            .render_project(&proxy, Snippets::default())
            .unwrap();
        assert!(conf.contains("proxy_pass  http://127.0.0.1:5173;"));
        assert!(conf.contains("Connection         $connection_upgrade;"));
    }

    #[test]
    fn user_presets_add_or_replace_and_ejected_files_pass_through() {
        let layout = layout();
        let presets = [
            UserPreset {
                name: "laravel".to_owned(),
                source: "# mine {{ project.id }} {{ upstream }}\n".to_owned(),
            },
            UserPreset {
                name: "octane".to_owned(),
                source:
                    "{% for listener in listeners %}{% include \"ochre/listen.j2\" %}{% endfor %}"
                        .to_owned(),
            },
        ];
        let renderer = renderer(&layout, &presets);
        let shop = shop();
        assert_eq!(
            renderer.render_project(&shop, Snippets::default()).unwrap(),
            "# mine shop php84\n"
        );
        let mut octane = shop.clone();
        octane.id = "fast".to_owned();
        octane.preset = "octane".to_owned();
        assert_eq!(
            renderer
                .render_project(&octane, Snippets::default())
                .unwrap(),
            "    listen  127.0.0.1:15100;\n    listen  127.0.0.1:15080;\n    server_name  shop.test admin.shop.test;\n"
        );
        let ejected = Served {
            project: &shop,
            snippets: Snippets::default(),
            ejected: Some("server { listen 127.0.0.1:15100; }\n"),
        };
        let files = renderer.render(&[], &[ejected]).unwrap();
        assert_eq!(
            file(&files, "projects/shop.conf"),
            "server { listen 127.0.0.1:15100; }\n"
        );

        let broken = [UserPreset {
            name: "bad".to_owned(),
            source: "{% if %}".to_owned(),
        }];
        let err = Renderer::new(&layout, Path::new("D:/n"), NO_TLS, &broken)
            .err()
            .unwrap();
        assert_eq!(err.template, "etc/templates/bad.conf.j2");
    }

    #[test]
    fn presets_match_the_names_projects_accept() {
        let names: Vec<&str> = PRESETS.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, crate::project::BUILT_IN_PRESETS);
    }

    #[test]
    fn a_missing_value_is_an_error_not_an_empty_string() {
        let layout = layout();
        let presets = [UserPreset {
            name: "typo".to_owned(),
            source: "{{ projet.id }}".to_owned(),
        }];
        let renderer = renderer(&layout, &presets);
        let mut project = shop();
        project.preset = "typo".to_owned();
        assert!(
            renderer
                .render_project(&project, Snippets::default())
                .is_err()
        );
    }
}
