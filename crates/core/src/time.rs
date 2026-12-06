// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// UTC timestamp like `2026-11-30T09:15:02.123Z`.
pub fn rfc3339(at: SystemTime) -> String {
    let since_epoch = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    rfc3339_from_unix(since_epoch.as_secs(), since_epoch.subsec_millis())
}

pub fn rfc3339_from_unix(secs: u64, millis: u32) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Parses what [`rfc3339`] writes (`YYYY-MM-DDTHH:MM:SS[.fff]Z`, UTC only).
pub fn parse_rfc3339(text: &str) -> Option<SystemTime> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' || !text.ends_with('Z') {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<u64> {
        let part = text.get(range)?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let millis = match &text[19..text.len() - 1] {
        "" => 0,
        fraction => {
            let digits = fraction.strip_prefix('.')?;
            if digits.is_empty() || digits.len() > 9 || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            format!("{digits:0<3}")[..3].parse::<u64>().ok()?
        }
    };
    let days = days_from_civil(year, month, day)?;
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second;
    UNIX_EPOCH.checked_add(Duration::from_millis(secs * 1000 + millis))
}

/// Inverse of [`civil_from_days`]; dates before 1970 are not supported.
pub(crate) fn days_from_civil(year: u64, month: u64, day: u64) -> Option<u64> {
    let year = if month <= 2 {
        year.checked_sub(1)?
    } else {
        year
    };
    let era = year / 400;
    let yoe = year % 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe).checked_sub(719_468)
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_instants() {
        assert_eq!(rfc3339_from_unix(0, 0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            rfc3339_from_unix(1_000_000_000, 5),
            "2001-09-09T01:46:40.005Z"
        );
        assert_eq!(
            rfc3339_from_unix(951_782_400, 0),
            "2000-02-29T00:00:00.000Z"
        );
        assert_eq!(
            rfc3339_from_unix(1_709_251_199, 999),
            "2024-02-29T23:59:59.999Z"
        );
        assert_eq!(
            rfc3339_from_unix(4_102_444_800, 0),
            "2100-01-01T00:00:00.000Z"
        );
    }

    #[test]
    fn parses_what_it_writes() {
        for (secs, millis) in [
            (0, 0),
            (951_782_400, 0),
            (1_709_251_199, 999),
            (1_796_000_000, 123),
            (4_102_444_800, 7),
        ] {
            let text = rfc3339_from_unix(secs, millis);
            let parsed = parse_rfc3339(&text).unwrap();
            assert_eq!(
                parsed,
                UNIX_EPOCH + Duration::from_millis(secs * 1000 + u64::from(millis)),
                "{text}"
            );
        }
        assert_eq!(
            parse_rfc3339("2026-11-30T00:53:20Z"),
            Some(UNIX_EPOCH + Duration::from_secs(1_796_000_000))
        );
        assert_eq!(
            parse_rfc3339("2026-11-30T00:53:20.1Z"),
            Some(UNIX_EPOCH + Duration::from_millis(1_796_000_000_100))
        );
    }

    #[test]
    fn rejects_other_shapes() {
        for bad in [
            "",
            "2026-11-30",
            "2026-11-30T00:53:20",
            "2026-11-30T00:53:20+03:00",
            "2026-13-30T00:53:20Z",
            "2026-11-30T24:00:00Z",
            "2026-11-30T00:53:20.Z",
            "1969-12-31T23:59:59Z",
            "2026-11-30 00:53:20Z",
            "2026-1a-30T00:53:20Z",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn from_system_time() {
        let at = UNIX_EPOCH + Duration::from_millis(1_796_000_000_123);
        assert_eq!(rfc3339(at), "2026-11-30T00:53:20.123Z");
    }
}
