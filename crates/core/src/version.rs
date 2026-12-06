// SPDX-License-Identifier: GPL-3.0-or-later

use std::fmt;
use std::str::FromStr;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid version {input:?}: expected {expected}")]
pub struct VersionError {
    input: String,
    expected: &'static str,
}

impl VersionError {
    pub fn new(input: &str, expected: &'static str) -> Self {
        VersionError {
            input: input.to_owned(),
            expected,
        }
    }
}

/// A `major.minor` line such as PHP 8.4. Projects and pools reference slots,
/// never patch versions. Composer's current line is major-only
/// ([`Slot::line`], written `2`): it follows every minor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Slot {
    pub major: u16,
    pub minor: u16,
}

/// The `minor` of a major-only slot; it sorts after every `major.minor`.
const LINE: u16 = u16::MAX;

impl Slot {
    /// A major-only slot, `2`: every 2.x release.
    pub fn line(major: u16) -> Self {
        Slot { major, minor: LINE }
    }

    pub fn is_line(self) -> bool {
        self.minor == LINE
    }

    /// `major.minor`, or a bare major where `lines` allows one (Composer's).
    pub fn parse_with_lines(s: &str, lines: bool) -> Result<Self, VersionError> {
        if lines && !s.contains('.') {
            return parse_number(s)
                .filter(|major| *major < LINE)
                .map(Slot::line)
                .ok_or_else(|| VersionError {
                    input: s.to_owned(),
                    expected: "major or major.minor, e.g. 2 or 2.2",
                });
        }
        s.parse()
    }

    /// `php84` for 8.4: the pool group and nginx upstream name.
    pub fn php_group(self) -> String {
        format!("php{}{}", self.major, self.minor)
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_line() {
            write!(f, "{}", self.major)
        } else {
            write!(f, "{}.{}", self.major, self.minor)
        }
    }
}

impl FromStr for Slot {
    type Err = VersionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || VersionError {
            input: s.to_owned(),
            expected: "major.minor, e.g. 8.4",
        };
        let (major, minor) = s.split_once('.').ok_or_else(err)?;
        Ok(Slot {
            major: parse_number(major).ok_or_else(err)?,
            minor: parse_number(minor)
                .filter(|minor| *minor < LINE)
                .ok_or_else(err)?,
        })
    }
}

/// A full release version, `X.Y.Z` with an optional fourth number `.R`
/// (MySQL's `8.4.13.1`) and an optional rebuild suffix `-N` (php.net's
/// `8.4.27-1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
    /// 0 when the version has three numbers.
    pub revision: u16,
    pub build: u16,
}

impl Version {
    pub fn slot(self) -> Slot {
        Slot {
            major: self.major,
            minor: self.minor,
        }
    }

    /// Whether a build of this version may report itself as `found`: a
    /// rebuild such as 8.3.36-1 still prints 8.3.36, and MySQL 8.4.13.1
    /// prints 8.4.13.
    pub fn reports_as(self, found: Version) -> bool {
        let release = Version { build: 0, ..self };
        found == self
            || (found.build == 0
                && (found == release
                    || (found.revision == 0
                        && found
                            == Version {
                                revision: 0,
                                ..release
                            })))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if self.revision > 0 {
            write!(f, ".{}", self.revision)?;
        }
        if self.build > 0 {
            write!(f, "-{}", self.build)?;
        }
        Ok(())
    }
}

impl FromStr for Version {
    type Err = VersionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || VersionError {
            input: s.to_owned(),
            expected: "X.Y.Z, X.Y.Z.R or X.Y.Z-N, e.g. 8.4.27-1",
        };
        let (numbers, build) = match s.split_once('-') {
            Some((numbers, build)) => (numbers, parse_number(build).ok_or_else(err)?),
            None => (s, 0),
        };
        let mut parts = numbers.split('.');
        let mut next = || parts.next().and_then(parse_number).ok_or_else(err);
        let version = Version {
            major: next()?,
            minor: next()?,
            patch: next()?,
            revision: match parts.next() {
                Some(revision) => parse_number(revision).ok_or_else(err)?,
                None => 0,
            },
            build,
        };
        if parts.next().is_some() {
            return Err(err());
        }
        Ok(version)
    }
}

/// Versions and slots travel as their text form (`"8.4.27-1"`, `"8.4"`), also
/// as JSON map keys.
macro_rules! serde_as_text {
    ($type:ty) => {
        impl serde::Serialize for $type {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> serde::Deserialize<'de> for $type {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                text.parse().map_err(serde::de::Error::custom)
            }
        }
    };
}

serde_as_text!(Slot);
serde_as_text!(Version);

/// Digits only: `str::parse` would also accept a leading `+`.
fn parse_number(s: &str) -> Option<u16> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rebuild_reports_its_release() {
        let v = |text: &str| text.parse::<Version>().unwrap();
        assert!(v("8.3.36-1").reports_as(v("8.3.36")));
        assert!(v("8.3.36-1").reports_as(v("8.3.36-1")));
        assert!(v("8.3.36").reports_as(v("8.3.36")));
        assert!(!v("8.3.36").reports_as(v("8.3.36-1")));
        assert!(!v("8.3.36-1").reports_as(v("8.3.35")));
        assert!(!v("8.3.36-2").reports_as(v("8.3.36-1")));
        assert!(v("8.4.13.1").reports_as(v("8.4.13")));
        assert!(v("8.4.13.1").reports_as(v("8.4.13.1")));
        assert!(!v("8.4.13").reports_as(v("8.4.13.1")));
        assert!(!v("8.4.13.1").reports_as(v("8.4.12")));
    }

    #[test]
    fn slot_parses_and_names_its_group() {
        let slot: Slot = "8.4".parse().unwrap();
        assert_eq!(slot, Slot { major: 8, minor: 4 });
        assert_eq!(slot.php_group(), "php84");
        assert_eq!(slot.to_string(), "8.4");
        assert_eq!("10.11".parse::<Slot>().unwrap().to_string(), "10.11");
    }

    #[test]
    fn a_line_slot_is_its_major_alone() {
        let line = Slot::line(2);
        assert_eq!(line.to_string(), "2");
        assert!(line.is_line());
        assert_eq!(Slot::parse_with_lines("2", true), Ok(line));
        assert_eq!(
            Slot::parse_with_lines("2.2", true),
            Ok(Slot { major: 2, minor: 2 })
        );
        assert!(Slot::parse_with_lines("2", false).is_err());
        assert!("2".parse::<Slot>().is_err());
        assert!(Slot::parse_with_lines("65535", true).is_err());
        assert!("2.65535".parse::<Slot>().is_err());
        assert!(Slot { major: 2, minor: 2 } < line);
    }

    #[test]
    fn slot_rejects_garbage() {
        for bad in ["", "8", "8.", ".4", "8.4.1", "8.x", "+8.4", " 8.4"] {
            assert!(bad.parse::<Slot>().is_err(), "{bad:?} should fail");
        }
    }

    #[test]
    fn version_parses_plain_and_suffixed() {
        let plain: Version = "8.4.27".parse().unwrap();
        assert_eq!(
            (plain.major, plain.minor, plain.patch, plain.build),
            (8, 4, 27, 0)
        );
        let rebuilt: Version = "8.4.27-1".parse().unwrap();
        assert_eq!(rebuilt.build, 1);
        assert_eq!(rebuilt.to_string(), "8.4.27-1");
        assert_eq!(rebuilt.slot(), Slot { major: 8, minor: 4 });
        assert_eq!("8.10.0".parse::<Version>().unwrap().minor, 10);
        let mysql: Version = "8.4.13.1".parse().unwrap();
        assert_eq!((mysql.patch, mysql.revision, mysql.build), (13, 1, 0));
        assert_eq!(mysql.to_string(), "8.4.13.1");
        assert_eq!(mysql.slot(), Slot { major: 8, minor: 4 });
    }

    #[test]
    fn rebuild_sorts_after_its_base_release() {
        let base: Version = "8.4.27".parse().unwrap();
        let rebuilt: Version = "8.4.27-1".parse().unwrap();
        let next: Version = "8.4.28".parse().unwrap();
        assert!(base < rebuilt && rebuilt < next);
        let four: Version = "8.4.27.1".parse().unwrap();
        assert!(rebuilt < four && four < next);
    }

    #[test]
    fn versions_are_text_in_json() {
        let version: Version = "8.4.27-1".parse().unwrap();
        assert_eq!(serde_json::to_string(&version).unwrap(), "\"8.4.27-1\"");
        let map: std::collections::BTreeMap<Version, u8> =
            serde_json::from_str(r#"{"8.4.28": 1, "8.4.27-1": 2}"#).unwrap();
        assert_eq!(map.keys().next(), Some(&version));
        assert!(serde_json::from_str::<Slot>("\"8.x\"").is_err());
    }

    #[test]
    fn version_rejects_garbage() {
        for bad in [
            "",
            "8.4",
            "8.4.27.1.2",
            "8.4.27.",
            "8.4.27-",
            "8.4.27-rc1",
            "8.4.x",
            "v8.4.27",
        ] {
            assert!(bad.parse::<Version>().is_err(), "{bad:?} should fail");
        }
    }
}
