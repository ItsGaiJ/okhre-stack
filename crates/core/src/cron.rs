// SPDX-License-Identifier: GPL-3.0-or-later

//! Five-field cron lines in local time: minute, hour, day of month, month and
//! day of week. Numbers only, with `*`, lists, ranges and steps; no names and
//! no `@daily`.

use std::fmt;

use crate::time::days_from_civil;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CronField {
    Minute,
    Hour,
    DayOfMonth,
    Month,
    DayOfWeek,
}

impl CronField {
    const ALL: [CronField; 5] = [
        CronField::Minute,
        CronField::Hour,
        CronField::DayOfMonth,
        CronField::Month,
        CronField::DayOfWeek,
    ];

    pub fn name(self) -> &'static str {
        match self {
            CronField::Minute => "minute",
            CronField::Hour => "hour",
            CronField::DayOfMonth => "day of month",
            CronField::Month => "month",
            CronField::DayOfWeek => "day of week",
        }
    }

    /// The values the field takes; day of week has 0 and 7 for Sunday.
    fn bounds(self) -> (u32, u32) {
        match self {
            CronField::Minute => (0, 59),
            CronField::Hour => (0, 23),
            CronField::DayOfMonth => (1, 31),
            CronField::Month => (1, 12),
            CronField::DayOfWeek => (0, 7),
        }
    }
}

impl fmt::Display for CronField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CronError {
    #[error(
        "a cron line has five fields (minute, hour, day of month, month, day of week), not {0}"
    )]
    FieldCount(usize),
    #[error(
        "{field} {text:?}: use numbers from {min} to {max}, ranges like 1-5, steps like */10 or 0-30/5, lists separated by commas, or *",
        min = field.bounds().0,
        max = field.bounds().1
    )]
    Field { field: CronField, text: String },
}

/// One minute on the local clock. Ordered by time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalMinute {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

impl LocalMinute {
    /// Minutes since 1970-01-01 00:00 on the same clock.
    fn serial(self) -> u64 {
        let days = days_from_civil(
            u64::from(self.year),
            u64::from(self.month),
            u64::from(self.day),
        )
        .unwrap_or(0);
        days * 1440 + u64::from(self.hour) * 60 + u64::from(self.minute)
    }

    /// 0 for Sunday to 6 for Saturday.
    pub fn weekday(self) -> u8 {
        // 1970-01-01 was a Thursday.
        ((self.serial() / 1440 + 4) % 7) as u8
    }
}

/// A parsed cron line. Each field is a set of bits, one per allowed value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    // As in Vixie cron, a day field written with a leading `*` (`*`, `*/2`)
    // does not restrict: when both day fields restrict, either may match.
    days_restricted: bool,
    weekdays_restricted: bool,
}

impl Cron {
    pub fn parse(line: &str) -> Result<Cron, CronError> {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(CronError::FieldCount(fields.len()));
        }
        let mut sets = [0u64; 5];
        for ((set, field), text) in sets.iter_mut().zip(CronField::ALL).zip(&fields) {
            *set = parse_field(field, text).ok_or_else(|| CronError::Field {
                field,
                text: (*text).to_owned(),
            })?;
        }
        let [minutes, hours, days, months, mut weekdays] = sets;
        if weekdays & (1 << 7) != 0 {
            weekdays = (weekdays | 1) & !(1 << 7);
        }
        Ok(Cron {
            minutes,
            hours,
            days,
            months,
            weekdays,
            days_restricted: !fields[2].starts_with('*'),
            weekdays_restricted: !fields[4].starts_with('*'),
        })
    }

    pub fn matches(&self, at: LocalMinute) -> bool {
        let has = |set: u64, value: u8| set & (1 << value) != 0;
        if !has(self.minutes, at.minute) || !has(self.hours, at.hour) || !has(self.months, at.month)
        {
            return false;
        }
        let day = has(self.days, at.day);
        let weekday = has(self.weekdays, at.weekday());
        if self.days_restricted && self.weekdays_restricted {
            day || weekday
        } else {
            day && weekday
        }
    }

    /// The simple shape the line has, for a choice in the window.
    pub fn shape(&self) -> Shape {
        let all = |field: CronField| {
            let (min, max) = field.bounds();
            (min..=max).fold(0u64, |set, value| set | 1 << value)
        };
        let single = |set: u64| (set.count_ones() == 1).then(|| set.trailing_zeros() as u8);
        let any_day = !self.days_restricted && self.days == all(CronField::DayOfMonth);
        let any_weekday =
            !self.weekdays_restricted && self.weekdays == all(CronField::DayOfWeek) & !(1 << 7);
        if !any_day || self.months != all(CronField::Month) {
            return Shape::Custom;
        }
        let every_hour = self.hours == all(CronField::Hour);
        match (single(self.minutes), single(self.hours), any_weekday) {
            _ if self.minutes == all(CronField::Minute) && every_hour && any_weekday => {
                Shape::EveryMinute
            }
            (Some(minute), _, true) if every_hour => Shape::Hourly { minute },
            (Some(minute), Some(hour), true) => Shape::Daily { hour, minute },
            (Some(minute), Some(hour), false) if self.weekdays_restricted => {
                match single(self.weekdays) {
                    Some(weekday) => Shape::Weekly {
                        weekday,
                        hour,
                        minute,
                    },
                    None => Shape::Custom,
                }
            }
            _ => Shape::Custom,
        }
    }
}

/// The lines the window offers without typing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    EveryMinute,
    Hourly {
        minute: u8,
    },
    Daily {
        hour: u8,
        minute: u8,
    },
    /// `weekday` 0 for Sunday to 6 for Saturday.
    Weekly {
        weekday: u8,
        hour: u8,
        minute: u8,
    },
    Custom,
}

impl Shape {
    /// The cron line for this shape; `None` for [`Shape::Custom`].
    pub fn line(self) -> Option<String> {
        Some(match self {
            Shape::EveryMinute => "* * * * *".to_owned(),
            Shape::Hourly { minute } => format!("{minute} * * * *"),
            Shape::Daily { hour, minute } => format!("{minute} {hour} * * *"),
            Shape::Weekly {
                weekday,
                hour,
                minute,
            } => format!("{minute} {hour} * * {weekday}"),
            Shape::Custom => return None,
        })
    }
}

fn parse_field(field: CronField, text: &str) -> Option<u64> {
    let (min, max) = field.bounds();
    let number = |part: &str| -> Option<u32> {
        if part.is_empty() || part.len() > 2 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse()
            .ok()
            .filter(|value| (min..=max).contains(value))
    };
    let mut set = 0u64;
    for item in text.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => {
                if step.is_empty() || step.len() > 2 || !step.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let step: u32 = step.parse().ok().filter(|step| *step > 0)?;
                (range, Some(step))
            }
            None => (item, None),
        };
        let (low, high) = if range == "*" {
            (min, max)
        } else if let Some((low, high)) = range.split_once('-') {
            let (low, high) = (number(low)?, number(high)?);
            if low > high {
                return None;
            }
            (low, high)
        } else {
            // `5/10` would read as a start with no end; cron implementations differ.
            if step.is_some() {
                return None;
            }
            let value = number(range)?;
            (value, value)
        };
        let step = step.unwrap_or(1);
        let mut value = low;
        while value <= high {
            set |= 1 << value;
            value += step;
        }
    }
    Some(set)
}

/// Says once per local minute whether the minute is new. When the clock goes
/// back an hour for daylight saving, the repeated minutes are not new, so
/// they run once; when it goes forward, the skipped minutes are never seen.
#[derive(Debug, Default)]
pub struct MinuteClock {
    last: Option<LocalMinute>,
}

impl MinuteClock {
    /// Further back than this, the clock was set by hand: start again from it.
    const SET_BACK_MINUTES: u64 = 3 * 60;

    pub fn tick(&mut self, now: LocalMinute) -> bool {
        if let Some(last) = self.last
            && now <= last
            && last.serial() - now.serial() <= Self::SET_BACK_MINUTES
        {
            return false;
        }
        self.last = Some(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: u16, month: u8, day: u8, hour: u8, minute: u8) -> LocalMinute {
        LocalMinute {
            year,
            month,
            day,
            hour,
            minute,
        }
    }

    fn cron(line: &str) -> Cron {
        Cron::parse(line).unwrap()
    }

    #[test]
    fn weekdays() {
        assert_eq!(at(1970, 1, 1, 0, 0).weekday(), 4);
        assert_eq!(at(2026, 12, 6, 12, 0).weekday(), 0);
        assert_eq!(at(2024, 2, 29, 23, 59).weekday(), 4);
        assert_eq!(at(2027, 1, 1, 0, 0).weekday(), 5);
    }

    #[test]
    fn every_minute() {
        let every = cron("* * * * *");
        assert!(every.matches(at(2026, 12, 6, 0, 0)));
        assert!(every.matches(at(2026, 12, 6, 23, 59)));
        assert!(every.matches(at(2028, 2, 29, 13, 7)));
    }

    #[test]
    fn lists_ranges_and_steps() {
        let line = cron("0,15,30-32 9-17/4 * * *");
        for minute in [0, 15, 30, 31, 32] {
            assert!(line.matches(at(2026, 12, 7, 13, minute)), "{minute}");
        }
        for minute in [1, 14, 29, 33] {
            assert!(!line.matches(at(2026, 12, 7, 13, minute)), "{minute}");
        }
        for hour in [9, 13, 17] {
            assert!(line.matches(at(2026, 12, 7, hour, 0)), "{hour}");
        }
        for hour in [8, 10, 12, 18] {
            assert!(!line.matches(at(2026, 12, 7, hour, 0)), "{hour}");
        }

        let quarter = cron("*/15 * * * *");
        assert!(quarter.matches(at(2026, 12, 7, 3, 45)));
        assert!(!quarter.matches(at(2026, 12, 7, 3, 50)));

        let months = cron("0 0 1 1-12/3 *");
        assert!(months.matches(at(2026, 10, 1, 0, 0)));
        assert!(!months.matches(at(2026, 11, 1, 0, 0)));
    }

    #[test]
    fn sunday_is_zero_or_seven() {
        let sunday = at(2026, 12, 6, 8, 0);
        assert!(cron("0 8 * * 0").matches(sunday));
        assert!(cron("0 8 * * 7").matches(sunday));
        assert!(cron("0 8 * * 5-7").matches(sunday));
        assert!(!cron("0 8 * * 1-6").matches(sunday));
        assert!(cron("0 8 * * 1-5").matches(at(2026, 12, 7, 8, 0)));
    }

    #[test]
    fn either_day_field_when_both_restrict() {
        // The 13th, or any Friday.
        let line = cron("0 0 13 * 5");
        assert!(line.matches(at(2026, 12, 13, 0, 0)));
        assert!(line.matches(at(2026, 12, 11, 0, 0)));
        assert!(!line.matches(at(2026, 12, 12, 0, 0)));

        // With a `*` day of week, only the 13th.
        let line = cron("0 0 13 * *");
        assert!(!line.matches(at(2026, 12, 11, 0, 0)));

        // `*/2` starts with `*`: both fields must match.
        let line = cron("0 0 */2 * 5");
        assert!(line.matches(at(2026, 12, 11, 0, 0)));
        assert!(!line.matches(at(2026, 12, 18, 0, 0)));
        assert!(!line.matches(at(2026, 12, 13, 0, 0)));
    }

    #[test]
    fn months_with_fewer_days() {
        let last = cron("0 12 31 * *");
        assert!(last.matches(at(2026, 12, 31, 12, 0)));
        assert!(last.matches(at(2027, 1, 31, 12, 0)));
        for month in [2, 4, 6, 9, 11] {
            for day in 28..=30 {
                assert!(!last.matches(at(2027, month, day, 12, 0)), "{month}-{day}");
            }
        }
        let leap = cron("0 0 29 2 *");
        assert!(leap.matches(at(2028, 2, 29, 0, 0)));
        assert!(!leap.matches(at(2027, 3, 1, 0, 0)));
    }

    #[test]
    fn refuses_what_it_does_not_read() {
        for (line, error) in [
            ("", CronError::FieldCount(0)),
            ("* * * *", CronError::FieldCount(4)),
            ("* * * * * *", CronError::FieldCount(6)),
            ("@daily", CronError::FieldCount(1)),
        ] {
            assert_eq!(Cron::parse(line), Err(error), "{line:?}");
        }
        for (line, field, text) in [
            ("60 * * * *", CronField::Minute, "60"),
            ("* 24 * * *", CronField::Hour, "24"),
            ("* * 0 * *", CronField::DayOfMonth, "0"),
            ("* * 32 * *", CronField::DayOfMonth, "32"),
            ("* * * 13 *", CronField::Month, "13"),
            ("* * * jan *", CronField::Month, "jan"),
            ("* * * * 8", CronField::DayOfWeek, "8"),
            ("* * * * mon", CronField::DayOfWeek, "mon"),
            ("*/0 * * * *", CronField::Minute, "*/0"),
            ("*/ * * * *", CronField::Minute, "*/"),
            ("*/+5 * * * *", CronField::Minute, "*/+5"),
            ("5/10 * * * *", CronField::Minute, "5/10"),
            ("10-5 * * * *", CronField::Minute, "10-5"),
            ("1,,2 * * * *", CronField::Minute, "1,,2"),
            ("-1 * * * *", CronField::Minute, "-1"),
            ("1- * * * *", CronField::Minute, "1-"),
            ("? * * * *", CronField::Minute, "?"),
            ("* * L * *", CronField::DayOfMonth, "L"),
            ("1-2-3 * * * *", CronField::Minute, "1-2-3"),
            ("*/5/2 * * * *", CronField::Minute, "*/5/2"),
        ] {
            assert_eq!(
                Cron::parse(line),
                Err(CronError::Field {
                    field,
                    text: text.to_owned()
                }),
                "{line:?}"
            );
        }
        assert!(Cron::parse("  0  12\t* * 1 ").is_ok());
    }

    #[test]
    fn shapes() {
        assert_eq!(cron("* * * * *").shape(), Shape::EveryMinute);
        assert_eq!(cron("5 * * * *").shape(), Shape::Hourly { minute: 5 });
        assert_eq!(
            cron("30 2 * * *").shape(),
            Shape::Daily {
                hour: 2,
                minute: 30
            }
        );
        assert_eq!(
            cron("0 9 * * 1").shape(),
            Shape::Weekly {
                weekday: 1,
                hour: 9,
                minute: 0
            }
        );
        assert_eq!(
            cron("0 9 * * 7").shape(),
            Shape::Weekly {
                weekday: 0,
                hour: 9,
                minute: 0
            }
        );
        for custom in [
            "*/5 * * * *",
            "0 */2 * * *",
            "0 9 * * 1-5",
            "0 9 1 * *",
            "0 9 * 6 *",
            "0 9 */2 * *",
            "0,30 * * * *",
            "* 9 * * *",
        ] {
            assert_eq!(cron(custom).shape(), Shape::Custom, "{custom}");
        }
        for shape in [
            Shape::EveryMinute,
            Shape::Hourly { minute: 59 },
            Shape::Daily {
                hour: 23,
                minute: 0,
            },
            Shape::Weekly {
                weekday: 6,
                hour: 0,
                minute: 15,
            },
        ] {
            let line = shape.line().unwrap();
            assert_eq!(cron(&line).shape(), shape, "{line}");
        }
        assert_eq!(Shape::Custom.line(), None);
    }

    #[test]
    fn a_minute_runs_once() {
        let mut clock = MinuteClock::default();
        assert!(clock.tick(at(2026, 12, 6, 10, 0)));
        assert!(!clock.tick(at(2026, 12, 6, 10, 0)));
        assert!(clock.tick(at(2026, 12, 6, 10, 1)));
        // A late wake-up skips minutes rather than catching up.
        assert!(clock.tick(at(2026, 12, 6, 10, 5)));
    }

    #[test]
    fn daylight_saving_repeats_once_and_skips() {
        // Clocks go back at 03:00 to 02:00: 02:00-02:59 come twice.
        let daily = cron("30 2 * * *");
        let mut clock = MinuteClock::default();
        let mut runs = 0;
        let minutes = (0..60)
            .map(|minute| at(2026, 10, 25, 2, minute))
            .chain((0..60).map(|minute| at(2026, 10, 25, 2, minute)))
            .chain((0..10).map(|minute| at(2026, 10, 25, 3, minute)));
        for minute in minutes {
            if clock.tick(minute) && daily.matches(minute) {
                runs += 1;
            }
        }
        assert_eq!(runs, 1);

        // Clocks go forward at 02:00 to 03:00: 02:30 never comes.
        let mut clock = MinuteClock::default();
        let mut runs = 0;
        let minutes = (50..60)
            .map(|minute| at(2026, 3, 29, 1, minute))
            .chain((0..60).map(|minute| at(2026, 3, 29, 3, minute)));
        for minute in minutes {
            if clock.tick(minute) && daily.matches(minute) {
                runs += 1;
            }
        }
        assert_eq!(runs, 0);
    }

    #[test]
    fn a_clock_set_back_by_hand_starts_again() {
        let mut clock = MinuteClock::default();
        assert!(clock.tick(at(2026, 12, 7, 10, 0)));
        assert!(!clock.tick(at(2026, 12, 7, 7, 0)));
        assert!(clock.tick(at(2026, 12, 6, 10, 0)));
        assert!(clock.tick(at(2026, 12, 6, 10, 1)));
    }
}
