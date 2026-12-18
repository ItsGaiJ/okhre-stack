// SPDX-License-Identifier: GPL-3.0-or-later

//! The notice bar's status line: the most important thing the user can fix,
//! one at a time, on the page it concerns. Errors from the user's own actions
//! show above it; see `view::Ui::notice`.

use okhre_proto::{ErrorCode, HostsStatus, TlsStatus, WarningCode};

use crate::state::GroupView;
use crate::view::NoticeView;

/// An update that failed its health check, as the agent reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolledBack {
    /// The tool and the patch that did not start: `PHP 8.4.30`.
    pub title: String,
    /// The patch active again.
    pub from: String,
}

pub struct Facts<'a> {
    pub hosts: Option<&'a HostsStatus>,
    /// Domains of the projects switched off. The agent leaves them out of the
    /// wanted entries, but the hosts file may keep them until the project goes.
    pub idle_domains: &'a [String],
    pub tls: Option<&'a TlsStatus>,
    pub groups: &'a [GroupView],
    pub rolled_back: Option<&'a RolledBack>,
}

/// The window's pages, by `page` in app-window.slint.
const SITES: usize = 1;
const SERVICES: usize = 2;
const VERSIONS: usize = 4;
const PAGES: usize = 7;

/// The page a status notice concerns.
fn page(code: &str) -> usize {
    match code {
        "service_blocked"
        | "service_blocked_unknown"
        | "vc_runtime_missing"
        | "restart_required" => SERVICES,
        "slot_rolled_back" => VERSIONS,
        // The hosts file and the CA serve the sites.
        _ => SITES,
    }
}

/// For each page, by number, its most important notice: the hosts file, the
/// CA, a service another program keeps from starting, a service to restart, a
/// rollback. An empty notice where a page has none. `dismissed` holds what the
/// user closed; a notice whose content changed shows again.
pub fn page_notices(facts: &Facts, dismissed: &[NoticeView]) -> Vec<NoticeView> {
    let mut out = vec![NoticeView::default(); PAGES];
    for notice in candidates(facts) {
        let shown = &mut out[page(&notice.code)];
        if shown.code.is_empty() && !dismissed.contains(&notice) {
            *shown = notice;
        }
    }
    out
}

fn candidates(facts: &Facts) -> Vec<NoticeView> {
    let mut out = Vec::new();
    if let Some(hosts) = facts.hosts {
        if hosts.malformed {
            out.push(NoticeView::new("hosts_malformed", "", ""));
        } else if !hosts.missing.is_empty() {
            out.push(
                NoticeView::new("hosts_out_of_sync", &hosts.missing.join(", "), "")
                    .with_action("update_hosts", ""),
            );
        } else {
            let extra: Vec<&str> = hosts
                .extra
                .iter()
                .filter(|domain| {
                    !facts
                        .idle_domains
                        .iter()
                        .any(|idle| idle.eq_ignore_ascii_case(domain))
                })
                .map(String::as_str)
                .collect();
            if !extra.is_empty() {
                out.push(
                    NoticeView::new("hosts_extra", &extra.join(", "), "")
                        .with_action("update_hosts", ""),
                );
            }
        }
    }
    if let Some(tls) = facts.tls
        && tls.ca_exists
        && !tls.ca_trusted
    {
        out.push(NoticeView::new("ca_not_trusted", "", "").with_action("trust", ""));
    }
    for group in facts.groups {
        let Some(error) = &group.error else {
            continue;
        };
        if error.code != ErrorCode::PortInUse {
            continue;
        }
        let param = |key: &str| match error.params.get(key) {
            Some(serde_json::Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        let process = param("process");
        out.push(if process.is_empty() {
            NoticeView::new("service_blocked_unknown", &group.title, &param("port"))
        } else {
            NoticeView::new("service_blocked", &group.title, &process)
        });
    }
    // Its button opens Microsoft's page, the notice's second value.
    for group in facts.groups {
        if group
            .error
            .as_ref()
            .is_some_and(|error| error.code == ErrorCode::VcRuntimeMissing)
        {
            out.push(NoticeView::new(
                "vc_runtime_missing",
                &group.title,
                okhre_core::VC_REDIST_PAGE,
            ));
        }
    }
    for group in facts.groups {
        let restart = group
            .warnings
            .iter()
            .find(|warning| warning.code == WarningCode::RestartRequired);
        if let Some(warning) = restart {
            let reason = warning
                .params
                .get("reason")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            out.push(
                NoticeView::new("restart_required", &group.title, reason)
                    .with_action("restart", &group.name),
            );
        }
    }
    if let Some(rolled) = facts.rolled_back {
        out.push(NoticeView::new(
            "slot_rolled_back",
            &rolled.title,
            &rolled.from,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Tone;
    use okhre_proto::Warning;

    /// The notice the page shows, if any.
    fn on(page: usize, facts: &Facts, dismissed: &[NoticeView]) -> Option<NoticeView> {
        let notice = page_notices(facts, dismissed).swap_remove(page);
        (!notice.code.is_empty()).then_some(notice)
    }

    fn hosts(missing: &[&str], extra: &[&str]) -> HostsStatus {
        HostsStatus {
            in_sync: missing.is_empty() && extra.is_empty(),
            missing: missing.iter().map(|d| (*d).to_owned()).collect(),
            extra: extra.iter().map(|d| (*d).to_owned()).collect(),
            root: "D:/okhre".to_owned(),
            malformed: false,
        }
    }

    fn tls(trusted: bool) -> TlsStatus {
        TlsStatus {
            ca_exists: true,
            ca_trusted: trusted,
            ca_cert: String::new(),
            ca_key: String::new(),
            imported_from_mkcert: false,
        }
    }

    fn pool_to_restart() -> GroupView {
        GroupView {
            name: "php84".to_owned(),
            title: "PHP 8.4".to_owned(),
            pool: true,
            project: false,
            running: 3,
            tone: Tone::Ok,
            restarts: 0,
            ports: (0, 0),
            run_switch: false,
            expanded: false,
            members: Vec::new(),
            error: None,
            warnings: vec![
                Warning::new(WarningCode::RestartRequired).with("reason", "max_requests"),
            ],
            tool: None,
            run: false,
            second_port: None,
            busy: 0,
            queued: 0,
        }
    }

    #[test]
    fn each_page_shows_its_most_important_and_dismissed_ones_step_aside() {
        let out_of_sync = hosts(&["shop.test", "blog.test"], &[]);
        let untrusted = tls(false);
        let groups = [pool_to_restart()];
        let facts = Facts {
            hosts: Some(&out_of_sync),
            idle_domains: &[],
            tls: Some(&untrusted),
            groups: &groups,
            rolled_back: None,
        };
        let first = on(SITES, &facts, &[]).unwrap();
        assert_eq!(first.code, "hosts_out_of_sync");
        assert_eq!(first.first, "shop.test, blog.test");
        assert_eq!(first.action, "update_hosts");

        let second = on(SITES, &facts, std::slice::from_ref(&first)).unwrap();
        assert_eq!(second.code, "ca_not_trusted");
        assert_eq!(on(SITES, &facts, &[first.clone(), second.clone()]), None);

        // Services has its own, whatever Sites shows.
        let restart = on(SERVICES, &facts, &[]).unwrap();
        assert_eq!(
            (
                restart.code.as_str(),
                restart.first.as_str(),
                restart.second.as_str()
            ),
            ("restart_required", "PHP 8.4", "max_requests")
        );
        assert_eq!(
            (restart.action.as_str(), restart.target.as_str()),
            ("restart", "php84")
        );
        assert_eq!(on(SERVICES, &facts, &[first, second, restart]), None);
        assert_eq!(on(0, &facts, &[]), None);
    }

    #[test]
    fn a_service_kept_from_starting_names_the_program() {
        let blocked = |process: Option<&str>| {
            let mut error = okhre_proto::ErrorBody::new(ErrorCode::PortInUse).with("port", 18025);
            if let Some(process) = process {
                error = error.with("pid", 812).with("process", process);
            }
            GroupView {
                name: "mailpit".to_owned(),
                title: "Mailpit".to_owned(),
                pool: false,
                error: Some(error),
                warnings: Vec::new(),
                ..pool_to_restart()
            }
        };
        let notice = |group: GroupView| {
            let groups = [group];
            let facts = Facts {
                hosts: None,
                idle_domains: &[],
                tls: None,
                groups: &groups,
                rolled_back: None,
            };
            on(SERVICES, &facts, &[]).unwrap()
        };
        assert_eq!(
            notice(blocked(Some("MailHog.exe"))),
            NoticeView::new("service_blocked", "Mailpit", "MailHog.exe")
        );
        assert_eq!(
            notice(blocked(None)),
            NoticeView::new("service_blocked_unknown", "Mailpit", "18025")
        );
    }

    #[test]
    fn a_php_without_its_runtime_links_to_microsofts_page() {
        let groups = [GroupView {
            error: Some(
                okhre_proto::ErrorBody::new(ErrorCode::VcRuntimeMissing)
                    .with("path", r"D:\okhre\bin\php\8.4.29\php-cgi.exe"),
            ),
            warnings: Vec::new(),
            ..pool_to_restart()
        }];
        let facts = Facts {
            hosts: None,
            idle_domains: &[],
            tls: None,
            groups: &groups,
            rolled_back: None,
        };
        assert_eq!(
            on(SERVICES, &facts, &[]),
            Some(NoticeView::new(
                "vc_runtime_missing",
                "PHP 8.4",
                "https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist"
            ))
        );
    }

    #[test]
    fn a_switched_off_project_keeps_its_hosts_entry_quietly() {
        let status = hosts(&[], &["shop.test", "old.test"]);
        let notice = |idle: &[String]| {
            let facts = Facts {
                hosts: Some(&status),
                idle_domains: idle,
                tls: None,
                groups: &[],
                rolled_back: None,
            };
            on(SITES, &facts, &[])
        };
        assert_eq!(
            notice(&["Shop.test".to_owned()]).map(|notice| notice.first),
            Some("old.test".to_owned())
        );
        assert_eq!(
            notice(&["shop.test".to_owned(), "old.test".to_owned()]),
            None
        );
    }

    #[test]
    fn a_dismissed_notice_shows_again_when_it_changes() {
        let before = hosts(&["shop.test"], &[]);
        let facts = |hosts| Facts {
            hosts: Some(hosts),
            idle_domains: &[],
            tls: None,
            groups: &[],
            rolled_back: None,
        };
        let dismissed = on(SITES, &facts(&before), &[]).unwrap();
        assert_eq!(
            on(SITES, &facts(&before), std::slice::from_ref(&dismissed)),
            None
        );
        let after = hosts(&["shop.test", "blog.test"], &[]);
        assert!(on(SITES, &facts(&after), &[dismissed]).is_some());
    }

    #[test]
    fn leftovers_and_rollbacks_have_their_own_notice() {
        let extra = hosts(&[], &["old.test"]);
        let rolled = RolledBack {
            title: "PHP 8.4.30".to_owned(),
            from: "8.4.29".to_owned(),
        };
        let trusted = tls(true);
        let facts = Facts {
            hosts: Some(&extra),
            idle_domains: &[],
            tls: Some(&trusted),
            groups: &[],
            rolled_back: Some(&rolled),
        };
        let notice = on(SITES, &facts, &[]).unwrap();
        assert_eq!(
            (notice.code.as_str(), notice.first.as_str()),
            ("hosts_extra", "old.test")
        );
        let notice = on(VERSIONS, &facts, &[]).unwrap();
        assert_eq!(
            (
                notice.code.as_str(),
                notice.first.as_str(),
                notice.second.as_str()
            ),
            ("slot_rolled_back", "PHP 8.4.30", "8.4.29")
        );
    }
}
