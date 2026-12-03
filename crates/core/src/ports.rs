// SPDX-License-Identifier: GPL-3.0-or-later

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
    fn http_tries_configured_then_fallbacks() {
        assert_eq!(http_candidates(80), vec![80, 15080, 25080, 35080, 45080]);
        assert_eq!(http_candidates(15080), vec![15080, 25080, 35080, 45080]);
        assert_eq!(http_candidates(60080), vec![15080, 25080, 35080, 45080]);
        assert_eq!(https_candidates(443), vec![443, 15443, 25443, 35443, 45443]);
    }
}
