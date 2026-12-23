//! The five-field cron schedules and Go durations of Argo CD's sync windows, read the way
//! `github.com/robfig/cron/v3` and `time.ParseDuration` read them. Argo CD enables no descriptors,
//! so `@daily` is an invalid schedule there.
use chrono::{Datelike, Days, NaiveDate, NaiveDateTime, TimeDelta, Timelike};

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
/// robfig/cron gives up on a schedule that does not fire within this many years.
const SEARCH_YEARS: i32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Field {
    bits: u64,
    /// The field holds a plain `*` or `?`, which changes how the two day fields combine.
    star: bool,
}

impl Field {
    fn has(self, value: u32) -> bool {
        self.bits & (1 << value) != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Schedule {
    minute: Field,
    hour: Field,
    day: Field,
    month: Field,
    weekday: Field,
}

impl Schedule {
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let fields: Vec<&str> = text.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields.as_slice() else {
            return Err(format!(
                "expected 5 schedule fields, found {}",
                fields.len()
            ));
        };
        Ok(Self {
            minute: field(minute, 0, 59, &[])?,
            hour: field(hour, 0, 23, &[])?,
            day: field(day, 1, 31, &[])?,
            month: field(month, 1, 12, &MONTHS)?,
            weekday: field(weekday, 0, 6, &WEEKDAYS)?,
        })
    }

    /// The first start strictly after `after`, or `None` when none comes within five years.
    pub(super) fn next(&self, after: NaiveDateTime) -> Option<NaiveDateTime> {
        let first = after
            .with_second(0)?
            .with_nanosecond(0)?
            .checked_add_signed(TimeDelta::minutes(1))?;
        let last_year = first.year() + SEARCH_YEARS;
        let mut date = first.date();
        let mut floor = (first.hour(), first.minute());
        while date.year() <= last_year {
            if self.month.has(date.month()) {
                if self.day_matches(date)
                    && let Some((hour, minute)) = self.time_from(floor)
                {
                    return date.and_hms_opt(hour, minute, 0);
                }
                date = date.checked_add_days(Days::new(1))?;
            } else {
                date = next_month(date)?;
            }
            floor = (0, 0);
        }
        None
    }

    fn time_from(&self, (hour, minute): (u32, u32)) -> Option<(u32, u32)> {
        let minute_from = |floor: u32| (floor..60).find(|minute| self.minute.has(*minute));
        if self.hour.has(hour)
            && let Some(minute) = minute_from(minute)
        {
            return Some((hour, minute));
        }
        let hour = (hour + 1..24).find(|hour| self.hour.has(*hour))?;
        Some((hour, minute_from(0)?))
    }

    fn day_matches(&self, date: NaiveDate) -> bool {
        let day = self.day.has(date.day());
        let weekday = self.weekday.has(date.weekday().num_days_from_sunday());
        if self.day.star || self.weekday.star {
            day && weekday
        } else {
            day || weekday
        }
    }
}

fn next_month(date: NaiveDate) -> Option<NaiveDate> {
    if date.month() == 12 {
        NaiveDate::from_ymd_opt(date.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(date.year(), date.month() + 1, 1)
    }
}

fn field(text: &str, min: u32, max: u32, names: &[&str]) -> Result<Field, String> {
    let mut result = Field {
        bits: 0,
        star: false,
    };
    for part in text.split(',').filter(|part| !part.is_empty()) {
        let number = |value: &str| {
            names
                .iter()
                .zip(min..)
                .find(|(name, _)| name.eq_ignore_ascii_case(value))
                .map(|(_, number)| number)
                .or_else(|| value.parse::<u32>().ok())
                .ok_or_else(|| format!("invalid schedule value {part}"))
        };
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (
                range,
                Some(
                    step.parse::<u32>()
                        .ok()
                        .filter(|step| *step > 0)
                        .ok_or_else(|| format!("invalid schedule step {part}"))?,
                ),
            ),
            None => (part, None),
        };
        let bounds: Vec<&str> = range.split('-').collect();
        let (start, end) = match bounds.as_slice() {
            ["*" | "?", ..] => {
                result.star |= step.is_none_or(|step| step == 1);
                (min, max)
            }
            // `N/step` means from N to the maximum.
            [start] if step.is_some() => (number(start)?, max),
            [start] => (number(start)?, number(start)?),
            [start, end] => (number(start)?, number(end)?),
            _ => return Err(format!("invalid schedule range {part}")),
        };
        if start < min || end > max || start > end {
            return Err(format!("schedule value {part} is out of range"));
        }
        for value in (start..=end).step_by(step.unwrap_or(1) as usize) {
            result.bits |= 1 << value;
        }
    }
    Ok(result)
}

/// A Go duration such as `1h30m`. It has no unit for days.
pub(super) fn duration(text: &str) -> Result<TimeDelta, String> {
    let invalid = || format!("invalid duration {text:?}");
    let (negative, mut rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if rest == "0" {
        return Ok(TimeDelta::zero());
    }
    if rest.is_empty() {
        return Err(invalid());
    }
    let mut total: i64 = 0;
    while !rest.is_empty() {
        let split = rest
            .find(|character: char| !character.is_ascii_digit() && character != '.')
            .ok_or_else(invalid)?;
        let (amount, tail) = rest.split_at(split);
        let (unit, length) = [
            ("ns", 1),
            ("us", 1_000),
            ("µs", 1_000),
            ("μs", 1_000),
            ("ms", 1_000_000),
            ("s", 1_000_000_000),
            ("m", 60_000_000_000),
            ("h", 3_600_000_000_000_i64),
        ]
        .into_iter()
        .find(|(unit, _)| tail.starts_with(unit))
        .ok_or_else(invalid)?;
        let (whole, fraction) = amount.split_once('.').unwrap_or((amount, ""));
        if whole.is_empty() && fraction.is_empty() || fraction.contains('.') {
            return Err(invalid());
        }
        let whole: i64 = if whole.is_empty() {
            0
        } else {
            whole.parse().map_err(|_| invalid())?
        };
        let mut place = length;
        let mut part = whole.checked_mul(length).ok_or_else(invalid)?;
        for digit in fraction.bytes() {
            place /= 10;
            part = part
                .checked_add(i64::from(digit - b'0') * place)
                .ok_or_else(invalid)?;
        }
        total = total.checked_add(part).ok_or_else(invalid)?;
        rest = &tail[unit.len()..];
    }
    Ok(TimeDelta::nanoseconds(if negative {
        -total
    } else {
        total
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap()
    }

    #[test]
    fn finds_the_next_start() {
        for (schedule, after, expected) in [
            // Strictly later than the given time.
            ("0 22 * * *", "2026-12-22 22:00:00", "2026-12-23 22:00:00"),
            ("0 22 * * *", "2026-12-22 21:59:59", "2026-12-22 22:00:00"),
            (
                "*/15 8-10 * * *",
                "2026-12-22 08:46:00",
                "2026-12-22 09:00:00",
            ),
            ("50/5 * * * *", "2026-12-22 08:56:00", "2026-12-22 09:50:00"),
            (
                "0 0 * * MON-fri",
                "2026-12-25 12:00:00",
                "2026-12-28 00:00:00",
            ),
            ("0 0 29 feb ?", "2026-12-22 00:00:00", "2028-02-29 00:00:00"),
            // Two restricted day fields match either; a star makes both apply.
            ("0 0 1 * 5", "2026-12-22 00:00:00", "2026-12-25 00:00:00"),
            ("0 0 1 * *", "2026-12-22 00:00:00", "2027-01-01 00:00:00"),
        ] {
            let next = Schedule::parse(schedule).unwrap().next(at(after));
            assert_eq!(next, Some(at(expected)), "{schedule} after {after}");
        }
        let never = Schedule::parse("0 0 30 2 *").unwrap();
        assert_eq!(never.next(at("2026-12-22 00:00:00")), None);
    }

    #[test]
    fn rejects_what_argo_cd_rejects() {
        for schedule in [
            "@daily",
            "0 0 * *",
            "0 0 0 * * *",
            "60 * * * *",
            "0 0 * * 7",
            "0 5-3 * * *",
            "0 */0 * * *",
            "0 0 * 1-2-3 *",
        ] {
            assert!(Schedule::parse(schedule).is_err(), "{schedule}");
        }
        // The last one is past the limit only with its fraction.
        for text in ["", "1d", "10", "h", "1h30", ".h", "9223372036.9s"] {
            assert!(duration(text).is_err(), "{text}");
        }
        assert_eq!(duration("1h30m"), Ok(TimeDelta::minutes(90)));
        assert_eq!(duration("1.5h"), Ok(TimeDelta::minutes(90)));
        assert_eq!(duration("-1h"), Ok(TimeDelta::hours(-1)));
    }
}
