// SPDX-License-Identifier: GPL-3.0-or-later

//! The notice bar's status line: the most important thing the user can fix,
//! one at a time. Errors from the user's own actions show above it; see
//! `view::Ui::notice`.

use ochre_proto::{HostsStatus, TlsStatus, WarningCode};

use crate::state::GroupView;
use crate::view::NoticeView;

/// An update that failed its health check, as the agent reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolledBack {
    pub title: String,
    /// The patch that did not start.
    pub to: String,
    /// The patch active again.
    pub from: String,
}

pub struct Facts<'a> {
    pub hosts: Option<&'a HostsStatus>,
    pub tls: Option<&'a TlsStatus>,
    pub groups: &'a [GroupView],
    pub rolled_back: Option<&'a RolledBack>,
}

/// Most important first: the hosts file, the CA, a service to restart, a
/// rollback. `dismissed` holds what the user closed; a notice whose content
/// changed shows again.
pub fn status_notice(facts: &Facts, dismissed: &[NoticeView]) -> Option<NoticeView> {
    candidates(facts)
        .into_iter()
        .find(|notice| !dismissed.contains(notice))
}

fn candidates(facts: &Facts) -> Vec<NoticeView> {
    let mut out = Vec::new();
    if let Some(hosts) = facts.hosts {
        if hosts.malformed {
            out.push(NoticeView::new("hosts_malformed", "", ""));
        } else if !hosts.in_sync {
            let names = if hosts.missing.is_empty() {
                &hosts.extra
            } else {
                &hosts.missing
            };
            let code = if hosts.missing.is_empty() {
                "hosts_extra"
            } else {
                "hosts_out_of_sync"
            };
            out.push(NoticeView::new(code, &names.join(", "), "").with_action("update_hosts", ""));
        }
    }
    if let Some(tls) = facts.tls
        && tls.ca_exists
        && !tls.ca_trusted
    {
        out.push(NoticeView::new("ca_not_trusted", "", "").with_action("trust", ""));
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
            &format!("{} {}", rolled.title, rolled.to),
            &rolled.from,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Tone;
    use ochre_proto::Warning;

    fn hosts(missing: &[&str], extra: &[&str]) -> HostsStatus {
        HostsStatus {
            in_sync: missing.is_empty() && extra.is_empty(),
            missing: missing.iter().map(|d| (*d).to_owned()).collect(),
            extra: extra.iter().map(|d| (*d).to_owned()).collect(),
            root: "D:/ochre".to_owned(),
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
            running: 3,
            tone: Tone::Ok,
            restarts: 0,
            ports: (0, 0),
            expanded: false,
            members: Vec::new(),
            error: None,
            warnings: vec![
                Warning::new(WarningCode::RestartRequired).with("reason", "max_requests"),
            ],
        }
    }

    #[test]
    fn the_most_important_comes_first_and_dismissed_ones_step_aside() {
        let out_of_sync = hosts(&["shop.test", "blog.test"], &[]);
        let untrusted = tls(false);
        let groups = [pool_to_restart()];
        let facts = Facts {
            hosts: Some(&out_of_sync),
            tls: Some(&untrusted),
            groups: &groups,
            rolled_back: None,
        };
        let first = status_notice(&facts, &[]).unwrap();
        assert_eq!(first.code, "hosts_out_of_sync");
        assert_eq!(first.first, "shop.test, blog.test");
        assert_eq!(first.action, "update_hosts");

        let second = status_notice(&facts, std::slice::from_ref(&first)).unwrap();
        assert_eq!(second.code, "ca_not_trusted");
        let third = status_notice(&facts, &[first.clone(), second.clone()]).unwrap();
        assert_eq!(
            (
                third.code.as_str(),
                third.first.as_str(),
                third.second.as_str()
            ),
            ("restart_required", "PHP 8.4", "max_requests")
        );
        assert_eq!(
            (third.action.as_str(), third.target.as_str()),
            ("restart", "php84")
        );
        assert_eq!(status_notice(&facts, &[first, second, third]), None);
    }

    #[test]
    fn a_dismissed_notice_shows_again_when_it_changes() {
        let before = hosts(&["shop.test"], &[]);
        let facts = |hosts| Facts {
            hosts: Some(hosts),
            tls: None,
            groups: &[],
            rolled_back: None,
        };
        let dismissed = status_notice(&facts(&before), &[]).unwrap();
        assert_eq!(
            status_notice(&facts(&before), std::slice::from_ref(&dismissed)),
            None
        );
        let after = hosts(&["shop.test", "blog.test"], &[]);
        assert!(status_notice(&facts(&after), &[dismissed]).is_some());
    }

    #[test]
    fn leftovers_and_rollbacks_have_their_own_notice() {
        let extra = hosts(&[], &["old.test"]);
        let rolled = RolledBack {
            title: "PHP 8.4".to_owned(),
            to: "8.4.30".to_owned(),
            from: "8.4.29".to_owned(),
        };
        let trusted = tls(true);
        let facts = Facts {
            hosts: Some(&extra),
            tls: Some(&trusted),
            groups: &[],
            rolled_back: Some(&rolled),
        };
        let notice = status_notice(&facts, &[]).unwrap();
        assert_eq!(
            (notice.code.as_str(), notice.first.as_str()),
            ("hosts_extra", "old.test")
        );
        let notice = status_notice(&facts, &[notice]).unwrap();
        assert_eq!(
            (
                notice.code.as_str(),
                notice.first.as_str(),
                notice.second.as_str()
            ),
            ("slot_rolled_back", "PHP 8.4 8.4.30", "8.4.29")
        );
    }
}
