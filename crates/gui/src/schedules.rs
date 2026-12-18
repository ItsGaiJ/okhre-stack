// SPDX-License-Identifier: GPL-3.0-or-later

//! The schedule panel's "When" choice, both ways: a cron line from it, and
//! it from a cron line. No Slint types here.

use okhre_core::cron::{Cron, Shape};

/// A line as the window shows and edits it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct When {
    /// `every-minute`, `hourly`, `daily`, `weekly` or `custom`.
    pub kind: &'static str,
    /// Hourly: the minute, `05`. Daily and weekly: `02:30`. Else empty.
    pub time: String,
    /// Weekly: `0` for Sunday to `6`. Else `1`, Monday, ready for a switch
    /// to weekly.
    pub weekday: String,
}

pub fn when(cron: &str) -> When {
    let shape = Cron::parse(cron).map_or(Shape::Custom, |cron| cron.shape());
    let (kind, time, weekday) = match shape {
        Shape::EveryMinute => ("every-minute", String::new(), 1),
        Shape::Hourly { minute } => ("hourly", format!("{minute:02}"), 1),
        Shape::Daily { hour, minute } => ("daily", format!("{hour:02}:{minute:02}"), 1),
        Shape::Weekly {
            weekday,
            hour,
            minute,
        } => ("weekly", format!("{hour:02}:{minute:02}"), weekday),
        Shape::Custom => ("custom", String::new(), 1),
    };
    When {
        kind,
        time,
        weekday: weekday.to_string(),
    }
}

/// The line for the panel's choice. Err: the notice code that says what to fix.
pub fn line(kind: &str, time: &str, weekday: &str, custom: &str) -> Result<String, &'static str> {
    let shape = match kind {
        "every-minute" => Shape::EveryMinute,
        "hourly" => Shape::Hourly {
            minute: minute_of(time).ok_or("schedule_minute_invalid")?,
        },
        "daily" => {
            let (hour, minute) = clock(time).ok_or("schedule_time_invalid")?;
            Shape::Daily { hour, minute }
        }
        "weekly" => {
            let (hour, minute) = clock(time).ok_or("schedule_time_invalid")?;
            let weekday = weekday
                .parse::<u8>()
                .ok()
                .filter(|day| *day <= 6)
                .ok_or("schedule_time_invalid")?;
            Shape::Weekly {
                weekday,
                hour,
                minute,
            }
        }
        _ => {
            let line = custom.split_whitespace().collect::<Vec<_>>().join(" ");
            return match Cron::parse(&line) {
                Ok(_) => Ok(line),
                Err(_) => Err("cron_invalid"),
            };
        }
    };
    shape.line().ok_or("cron_invalid")
}

/// `5`, `05` or `:05`.
fn minute_of(text: &str) -> Option<u8> {
    let text = text.trim();
    number(text.strip_prefix(':').unwrap_or(text), 59)
}

/// `14:30`, `9:05`, or an hour alone, `9`.
fn clock(text: &str) -> Option<(u8, u8)> {
    let text = text.trim();
    let (hour, minute) = text.split_once(':').unwrap_or((text, "00"));
    if minute.len() != 2 {
        return None;
    }
    Some((number(hour, 23)?, number(minute, 59)?))
}

fn number(text: &str, max: u8) -> Option<u8> {
    if text.is_empty() || text.len() > 2 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|value| *value <= max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_read_as_a_choice() {
        let when_of = |cron| {
            let when = when(cron);
            (when.kind, when.time, when.weekday)
        };
        assert_eq!(
            when_of("* * * * *"),
            ("every-minute", String::new(), "1".into())
        );
        assert_eq!(when_of("5 * * * *"), ("hourly", "05".into(), "1".into()));
        assert_eq!(when_of("30 2 * * *"), ("daily", "02:30".into(), "1".into()));
        assert_eq!(when_of("0 9 * * 7"), ("weekly", "09:00".into(), "0".into()));
        assert_eq!(
            when_of("*/5 * * * *"),
            ("custom", String::new(), "1".into())
        );
        assert_eq!(when_of("broken"), ("custom", String::new(), "1".into()));
    }

    #[test]
    fn a_choice_makes_a_line() {
        assert_eq!(line("every-minute", "", "", ""), Ok("* * * * *".into()));
        assert_eq!(line("hourly", ":05", "", ""), Ok("5 * * * *".into()));
        assert_eq!(line("hourly", "7", "", ""), Ok("7 * * * *".into()));
        assert_eq!(line("daily", " 2:30 ", "", ""), Ok("30 2 * * *".into()));
        assert_eq!(line("daily", "23", "", ""), Ok("0 23 * * *".into()));
        assert_eq!(line("weekly", "09:00", "0", ""), Ok("0 9 * * 0".into()));
        assert_eq!(
            line("custom", "", "", " */5  * * * 1-5 "),
            Ok("*/5 * * * 1-5".into())
        );

        assert_eq!(line("hourly", "60", "", ""), Err("schedule_minute_invalid"));
        assert_eq!(line("hourly", "", "", ""), Err("schedule_minute_invalid"));
        assert_eq!(line("daily", "24:00", "", ""), Err("schedule_time_invalid"));
        assert_eq!(line("daily", "9:5", "", ""), Err("schedule_time_invalid"));
        assert_eq!(line("daily", "9h30", "", ""), Err("schedule_time_invalid"));
        assert_eq!(
            line("weekly", "09:00", "7", ""),
            Err("schedule_time_invalid")
        );
        assert_eq!(line("custom", "", "", "@daily"), Err("cron_invalid"));
        assert_eq!(line("custom", "", "", ""), Err("cron_invalid"));
    }
}
