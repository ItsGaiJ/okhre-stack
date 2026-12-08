// SPDX-License-Identifier: GPL-3.0-or-later

use std::ops::RangeInclusive;

use crate::slots::Tool;
use crate::version::Slot;

/// Windows' dynamic (ephemeral) range starts here; no Ochre port may reach it.
pub const DYNAMIC_RANGE_START: u16 = 49152;

pub const PORT_BASE: u16 = 15000;

/// Members of a PHP version; the version's first port is its dispatcher's.
pub const MAX_POOL_INSTANCES: u8 = 9;

/// Fallback for nginx's HTTP port when the configured one (normally 80) is busy.
pub const HTTP_FALLBACK_PORT: u16 = 15080;

/// Fallback for nginx's HTTPS port when the configured one (normally 443) is busy.
pub const HTTPS_FALLBACK_PORT: u16 = 15443;

const BAND: u16 = 10000;

/// Where a service's port is picked at install, the first free one: MySQL
/// 15306–15349, Redis 15379–15389, Mailpit's SMTP 11025, RustFS's S3 API 15090.
pub fn service_range(tool: Tool) -> Option<RangeInclusive<u16>> {
    match tool {
        Tool::Mysql => Some(15306..=15349),
        Tool::Redis => Some(15379..=15389),
        Tool::Mailpit => Some(11025..=11025),
        Tool::Rustfs => Some(15090..=15090),
        Tool::Php | Tool::Nginx | Tool::Composer => None,
    }
}

/// The second port of a two-port service: Mailpit's web UI, RustFS's console.
pub fn service_second_port(tool: Tool) -> Option<u16> {
    match tool {
        Tool::Mailpit => Some(18025),
        Tool::Rustfs => Some(15091),
        _ => None,
    }
}

/// The first port of `range` that `taken` does not hold.
pub fn first_free(range: RangeInclusive<u16>, taken: impl Fn(u16) -> bool) -> Option<u16> {
    range.into_iter().find(|&port| !taken(port))
}

/// A TCP range Windows keeps from programs (Hyper-V, WSL, Docker reserve
/// them at boot).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExcludedRange {
    pub start: u16,
    pub end: u16,
    /// Set with `netsh … add excludedportrange`: an explicit bind still
    /// works inside it; a dynamic one refuses every bind with 10013.
    pub administered: bool,
}

impl ExcludedRange {
    pub fn contains(&self, port: u16) -> bool {
        (self.start..=self.end).contains(&port)
    }
}

/// The rows of `netsh int ipv4 show excludedportrange protocol=tcp`: two
/// numbers, then `*` for an administered range. Its headings are
/// translated, so every other line is left out.
pub fn parse_excluded_ranges(text: &str) -> Vec<ExcludedRange> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let start = words.next()?.parse().ok()?;
            let end = words.next()?.parse().ok()?;
            let administered = match (words.next(), words.next()) {
                (None, _) => false,
                (Some("*"), None) => true,
                _ => return None,
            };
            (start <= end).then_some(ExcludedRange {
                start,
                end,
                administered,
            })
        })
        .collect()
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PortError {
    #[error("pool instance {instance} is outside 1..={MAX_POOL_INSTANCES}")]
    InstanceOutOfRange { instance: u8 },
    #[error("PHP {slot} has no port: the scheme needs major 5-9 and minor 0-9")]
    SlotOutOfRange { slot: Slot },
}

/// Default port of a pool member: `base + major×100 + minor×10 + instance`,
/// so php84-1 gets 15841: the version's first port is its dispatcher's.
pub fn php_pool_port(slot: Slot, instance: u8) -> Result<u16, PortError> {
    if !(1..=MAX_POOL_INSTANCES).contains(&instance) {
        return Err(PortError::InstanceOutOfRange { instance });
    }
    Ok(php_dispatcher_port(slot)? + u16::from(instance))
}

/// The port nginx sends a PHP version's requests to: 15840 for 8.4.
pub fn php_dispatcher_port(slot: Slot) -> Result<u16, PortError> {
    // PHP 5-9 maps to 155xx-159xx, which keeps pools clear of the 150xx-154xx service ports.
    if !(5..=9).contains(&slot.major) || slot.minor > 9 {
        return Err(PortError::SlotOutOfRange { slot });
    }
    Ok(PORT_BASE + slot.major * 100 + slot.minor * 10)
}

/// Ports to try in order: `preferred`, then the same last four digits in each
/// higher band (15840 → 25840 → 35840 → 45840), never reaching the dynamic range.
/// Ports below 10000 (80, 443) have no bands and yield only themselves.
pub fn band_candidates(preferred: u16) -> Vec<u16> {
    if preferred == 0 || preferred >= DYNAMIC_RANGE_START {
        return Vec::new();
    }
    if preferred < BAND {
        return vec![preferred];
    }
    let last_four = preferred % BAND;
    (preferred / BAND..)
        .map_while(|band| band.checked_mul(BAND)?.checked_add(last_four))
        .take_while(|&port| port < DYNAMIC_RANGE_START)
        .collect()
}

/// nginx HTTP candidates: the configured port, then 15080 and its bands.
pub fn http_candidates(configured: u16) -> Vec<u16> {
    candidates_with_fallback(configured, HTTP_FALLBACK_PORT)
}

/// nginx HTTPS candidates: the configured port, then 15443 and its bands.
pub fn https_candidates(configured: u16) -> Vec<u16> {
    candidates_with_fallback(configured, HTTPS_FALLBACK_PORT)
}

fn candidates_with_fallback(configured: u16, fallback: u16) -> Vec<u16> {
    let mut out = Vec::new();
    if configured != 0 && configured < DYNAMIC_RANGE_START {
        out.push(configured);
    }
    for port in band_candidates(fallback) {
        if !out.contains(&port) {
            out.push(port);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_ports_follow_phase_0s_plan() {
        assert_eq!(service_range(Tool::Mysql), Some(15306..=15349));
        assert_eq!(service_range(Tool::Php), None);
        assert_eq!(service_second_port(Tool::Mailpit), Some(18025));
        assert_eq!(service_second_port(Tool::Mysql), None);
        assert_eq!(first_free(15306..=15349, |port| port < 15308), Some(15308));
        assert_eq!(first_free(11025..=11025, |_| true), None);
    }

    fn slot(major: u16, minor: u16) -> Slot {
        Slot { major, minor }
    }

    #[test]
    fn pool_ports_follow_the_formula() {
        assert_eq!(php_dispatcher_port(slot(8, 4)), Ok(15840));
        assert_eq!(php_pool_port(slot(8, 4), 1), Ok(15841));
        assert_eq!(php_pool_port(slot(8, 4), 3), Ok(15843));
        assert_eq!(php_pool_port(slot(8, 4), 9), Ok(15849));
        assert_eq!(php_pool_port(slot(7, 4), 1), Ok(15741));
        assert_eq!(php_dispatcher_port(slot(5, 6)), Ok(15560));
    }

    #[test]
    fn pool_port_rejects_bad_instances_and_slots() {
        assert_eq!(
            php_pool_port(slot(8, 4), 0),
            Err(PortError::InstanceOutOfRange { instance: 0 })
        );
        assert_eq!(
            php_pool_port(slot(8, 4), 10),
            Err(PortError::InstanceOutOfRange { instance: 10 })
        );
        assert!(php_pool_port(slot(8, 10), 1).is_err());
        assert!(php_dispatcher_port(slot(8, 10)).is_err());
        assert!(php_pool_port(slot(10, 0), 1).is_err());
        assert!(php_pool_port(slot(4, 4), 1).is_err());
    }

    #[test]
    fn bands_keep_last_four_digits() {
        assert_eq!(band_candidates(15840), vec![15840, 25840, 35840, 45840]);
        assert_eq!(band_candidates(11025), vec![11025, 21025, 31025, 41025]);
    }

    #[test]
    fn bands_never_reach_the_dynamic_range() {
        for preferred in [15000, 19999, 29999, 39151, 45840, 49151] {
            for port in band_candidates(preferred) {
                assert!(port < DYNAMIC_RANGE_START, "{preferred} produced {port}");
            }
        }
        assert_eq!(band_candidates(39999), vec![39999]);
        assert_eq!(band_candidates(49152), Vec::<u16>::new());
        assert_eq!(band_candidates(60000), Vec::<u16>::new());
        assert_eq!(band_candidates(0), Vec::<u16>::new());
    }

    #[test]
    fn low_ports_do_not_enter_bands() {
        assert_eq!(band_candidates(80), vec![80]);
        assert_eq!(band_candidates(9999), vec![9999]);
    }

    #[test]
    fn excluded_ranges_are_read_from_the_rows_alone() {
        let text = "\r
Protocole tcp Plages d'exclusion de ports\r
\r
Port de début    Port de fin\r
----------    --------\r
      5357        5357\r
     50000       50059     *\r
     15300       15399\r
\r
* - Exclusions de ports administrées.\r
";
        let ranges = parse_excluded_ranges(text);
        assert_eq!(
            ranges,
            vec![
                ExcludedRange {
                    start: 5357,
                    end: 5357,
                    administered: false
                },
                ExcludedRange {
                    start: 50000,
                    end: 50059,
                    administered: true
                },
                ExcludedRange {
                    start: 15300,
                    end: 15399,
                    administered: false
                },
            ]
        );
        assert!(ranges[2].contains(15379));
        assert!(!ranges[2].contains(15400));
        assert_eq!(parse_excluded_ranges("1 2 3\n9 4\n70000 70001"), Vec::new());
    }

    #[test]
    fn http_tries_configured_then_fallbacks() {
        assert_eq!(http_candidates(80), vec![80, 15080, 25080, 35080, 45080]);
        assert_eq!(http_candidates(15080), vec![15080, 25080, 35080, 45080]);
        assert_eq!(http_candidates(60080), vec![15080, 25080, 35080, 45080]);
        assert_eq!(https_candidates(443), vec![443, 15443, 25443, 35443, 45443]);
    }
}
