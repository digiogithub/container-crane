//! Five-field cron expressions (`minute hour day-of-month month day-of-week`), in UTC.
//!
//! Fields take `*`, numbers, ranges `a-b`, lists `a,b` and steps `*/n` / `a-b/n`;
//! day-of-week is 0-7 (0 and 7 are Sunday). As in classic cron, when both day fields
//! are restricted a day matches if either does. `@hourly`, `@daily` (`@midnight`),
//! `@weekly`, `@monthly` and `@yearly` (`@annually`) are accepted.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    days_restricted: bool,
    weekdays_restricted: bool,
}

fn field(s: &str, min: u32, max: u32, name: &str) -> Result<(u64, bool), String> {
    let mut bits = 0u64;
    let mut restricted = true;
    for part in s.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, st)) => {
                let st: u32 = st.parse().map_err(|_| format!("{name}: invalid step {st:?}"))?;
                if st == 0 {
                    return Err(format!("{name}: the step must be positive"));
                }
                (r, st)
            }
            None => (part, 1),
        };
        let num = |v: &str| -> Result<u32, String> {
            let n: u32 = v.parse().map_err(|_| format!("{name}: invalid value {v:?}"))?;
            if n < min || n > max {
                return Err(format!("{name}: {n} is outside {min}-{max}"));
            }
            Ok(n)
        };
        let (lo, hi) = if range == "*" {
            if step == 1 && s == "*" {
                restricted = false;
            }
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            let (a, b) = (num(a)?, num(b)?);
            if a > b {
                return Err(format!("{name}: empty range {a}-{b}"));
            }
            (a, b)
        } else {
            let a = num(range)?;
            // `5/15` means from 5 to the end, every 15.
            (a, if part.contains('/') { max } else { a })
        };
        let mut v = lo;
        while v <= hi {
            bits |= 1 << v;
            v += step;
        }
    }
    Ok((bits, restricted))
}

impl Cron {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let expr = expr.trim();
        let expanded = match expr.to_ascii_lowercase().as_str() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            _ => expr,
        };
        let parts: Vec<&str> = expanded.split_whitespace().collect();
        if parts.len() != 5 {
            return Err("a cron rule has five fields: minute hour day-of-month month day-of-week".into());
        }
        let (minutes, _) = field(parts[0], 0, 59, "minute")?;
        let (hours, _) = field(parts[1], 0, 23, "hour")?;
        let (days, days_restricted) = field(parts[2], 1, 31, "day of month")?;
        let (months, _) = field(parts[3], 1, 12, "month")?;
        let (mut weekdays, weekdays_restricted) = field(parts[4], 0, 7, "day of week")?;
        if weekdays & (1 << 7) != 0 {
            weekdays |= 1;
        }
        Ok(Self { minutes, hours, days, months, weekdays, days_restricted, weekdays_restricted })
    }

    /// Whether the minute containing `unix` (UTC) matches.
    pub fn matches(&self, unix: i64) -> bool {
        let Ok(t) = time::OffsetDateTime::from_unix_timestamp(unix) else { return false };
        let has = |bits: u64, v: u32| bits & (1 << v) != 0;
        let day = has(self.days, u32::from(t.day()));
        let weekday = has(self.weekdays, u32::from(t.weekday().number_days_from_sunday()));
        let day_ok = match (self.days_restricted, self.weekdays_restricted) {
            (true, true) => day || weekday,
            _ => day && weekday,
        };
        has(self.minutes, u32::from(t.minute()))
            && has(self.hours, u32::from(t.hour()))
            && has(self.months, u32::from(u8::from(t.month())))
            && day_ok
    }

    /// The first matching minute strictly after `unix` (within about four years).
    pub fn next_after(&self, unix: i64) -> Option<i64> {
        let mut t = (unix.div_euclid(60) + 1) * 60;
        let end = t + 4 * 366 * 86_400;
        while t < end {
            if self.matches(t) {
                return Some(t);
            }
            t += 60;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-14T17:30:00Z is a Monday.
    const MON_1730: i64 = 1_797_269_400;

    #[test]
    fn parses() {
        assert!(Cron::parse("0 3 * * *").is_ok());
        assert!(Cron::parse("*/15 1-5,22 1 */2 1-5").is_ok());
        assert!(Cron::parse("@daily").is_ok());
        assert!(Cron::parse("0 3 * *").is_err());
        assert!(Cron::parse("60 * * * *").is_err());
        assert!(Cron::parse("* * 0 * *").is_err());
        assert!(Cron::parse("*/0 * * * *").is_err());
        assert!(Cron::parse("5-1 * * * *").is_err());
        assert!(Cron::parse("a * * * *").is_err());
    }

    #[test]
    fn matching() {
        let t = time::OffsetDateTime::from_unix_timestamp(MON_1730).unwrap();
        assert_eq!((t.hour(), t.minute(), t.weekday()), (17, 30, time::Weekday::Monday));
        assert!(Cron::parse("30 17 * * *").unwrap().matches(MON_1730 + 59));
        assert!(!Cron::parse("31 17 * * *").unwrap().matches(MON_1730));
        assert!(Cron::parse("*/10 * * * 1").unwrap().matches(MON_1730));
        assert!(!Cron::parse("*/10 * * * 0").unwrap().matches(MON_1730));
        assert!(Cron::parse("30 17 * * 7").unwrap().matches(MON_1730 - 86_400), "7 is Sunday");
        // Both day fields restricted: either matches (the 14th, or a Friday).
        assert!(Cron::parse("30 17 14 * 5").unwrap().matches(MON_1730));
        assert!(Cron::parse("30 17 1 * 1").unwrap().matches(MON_1730));
        assert!(!Cron::parse("30 17 1 * 5").unwrap().matches(MON_1730));
        // Only day-of-month restricted: day-of-week `*` does not widen it.
        assert!(!Cron::parse("30 17 1 * *").unwrap().matches(MON_1730));
        assert!(Cron::parse("5/20 * * * *").unwrap().matches(MON_1730 - 30 * 60 + 25 * 60));
    }

    #[test]
    fn next() {
        let c = Cron::parse("0 3 * * *").unwrap();
        let n = c.next_after(MON_1730).unwrap();
        assert_eq!(n, MON_1730 - 17 * 3600 - 30 * 60 + 86_400 + 3 * 3600);
        assert_eq!(Cron::parse("30 17 * * *").unwrap().next_after(MON_1730).unwrap(), MON_1730 + 86_400);
    }
}
