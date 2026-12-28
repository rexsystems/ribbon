//! Five-field cron expressions with the semantics of dragonmantank/cron-expression
//! (used by Pterodactyl for schedules): lists, ranges, steps, month and day
//! names, `?`, `L` (last day of month), `nL` (last weekday n of the month),
//! `n#k` (k-th weekday n), `7` as Sunday, and day-of-month OR day-of-week
//! when both are restricted.

use chrono::{
    DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc,
};

#[derive(Debug, Clone)]
enum Dom {
    Values(Vec<bool>),
    Last,
}

#[derive(Debug, Clone)]
enum DowItem {
    Day(u32),
    LastOf(u32),
    Nth(u32, u32),
}

#[derive(Debug, Clone)]
pub struct Cron {
    minutes: Vec<bool>,
    hours: Vec<bool>,
    dom: Vec<Dom>,
    dom_any: bool,
    months: Vec<bool>,
    dow: Vec<DowItem>,
    dow_any: bool,
}

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const DAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

fn value(s: &str, names: &[&str], offset: u32) -> Option<u32> {
    if let Ok(n) = s.parse::<u32>() {
        return Some(n);
    }
    let up = s.to_ascii_uppercase();
    names
        .iter()
        .position(|n| *n == up)
        .map(|i| i as u32 + offset)
}

/// Expand a plain field (no L/#/W) into a set of allowed values.
fn expand(field: &str, min: u32, max: u32, names: &[&str], offset: u32) -> Option<Vec<bool>> {
    let mut set = vec![false; max as usize + 1];
    for part in field.split(',') {
        if part.is_empty() {
            return None;
        }
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (r, Some(s.parse::<u32>().ok().filter(|s| *s > 0)?)),
            None => (part, None),
        };
        let (start, end) = if range == "*" || range == "?" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a, names, offset)?, value(b, names, offset)?)
        } else {
            if step.is_some() {
                return None;
            }
            let v = value(range, names, offset)?;
            (v, v)
        };
        let (lo, hi) = (start.min(end), start.max(end));
        if lo < min || hi > max {
            return None;
        }
        let step = step.unwrap_or(1);
        // PHP's range() also counts down when the start is after the end.
        if start <= end {
            let mut v = start;
            while v <= end {
                set[v as usize] = true;
                v += step;
            }
        } else {
            let mut v = start as i64;
            while v >= end as i64 {
                set[v as usize] = true;
                v -= step as i64;
            }
        }
    }
    Some(set)
}

impl Cron {
    pub fn parse(minute: &str, hour: &str, dom: &str, month: &str, dow: &str) -> Option<Cron> {
        let minutes = expand(minute.trim(), 0, 59, &[], 0)?;
        let hours = expand(hour.trim(), 0, 23, &[], 0)?;
        let months = expand(month.trim(), 1, 12, &MONTHS, 1)?;
        let dom_t = dom.trim();
        let dom_any = dom_t == "*" || dom_t == "?";
        let mut dom_items = vec![];
        for part in dom_t.split(',') {
            if part.eq_ignore_ascii_case("L") {
                dom_items.push(Dom::Last);
            } else {
                dom_items.push(Dom::Values(expand(part, 1, 31, &[], 0)?));
            }
        }
        let dow_t = dow.trim();
        let dow_any = dow_t == "*" || dow_t == "?";
        let mut dow_items = vec![];
        for part in dow_t.split(',') {
            if let Some((d, n)) = part.split_once('#') {
                let d = value(d, &DAYS, 0)? % 7;
                let n: u32 = n.parse().ok().filter(|n| (1..=5).contains(n))?;
                dow_items.push(DowItem::Nth(d, n));
            } else if let Some(d) = part.strip_suffix('L').or_else(|| part.strip_suffix('l')) {
                dow_items.push(DowItem::LastOf(value(d, &DAYS, 0)? % 7));
            } else {
                let set = expand(part, 0, 7, &DAYS, 0)?;
                for (i, on) in set.iter().enumerate() {
                    if *on {
                        dow_items.push(DowItem::Day(i as u32 % 7));
                    }
                }
            }
        }
        Some(Cron {
            minutes,
            hours,
            dom: dom_items,
            dom_any,
            months,
            dow: dow_items,
            dow_any,
        })
    }

    fn dom_matches(&self, d: NaiveDate) -> bool {
        let last = last_day(d.year(), d.month());
        self.dom.iter().any(|item| match item {
            Dom::Last => d.day() == last,
            Dom::Values(v) => v[d.day() as usize],
        })
    }

    fn dow_matches(&self, d: NaiveDate) -> bool {
        let wd = d.weekday().num_days_from_sunday();
        let last = last_day(d.year(), d.month());
        self.dow.iter().any(|item| match item {
            DowItem::Day(x) => *x == wd,
            DowItem::LastOf(x) => *x == wd && d.day() + 7 > last,
            DowItem::Nth(x, n) => *x == wd && (d.day() - 1) / 7 + 1 == *n,
        })
    }

    fn day_matches(&self, d: NaiveDate) -> bool {
        match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (false, true) => self.dom_matches(d),
            (true, false) => self.dow_matches(d),
            (false, false) => self.dom_matches(d) || self.dow_matches(d),
        }
    }

    /// The next run strictly after `from` (seconds dropped), like `getNextRunDate()`.
    #[cfg(test)]
    pub fn next_after(&self, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.next_after_naive(from.naive_utc()).map(|n| n.and_utc())
    }

    /// The next run after `from`, with the expression read as wall-clock time in
    /// `tz`. Times skipped by a DST change are skipped; repeated ones run once.
    pub fn next_after_in<Tz: TimeZone>(
        &self,
        from: DateTime<Utc>,
        tz: &Tz,
    ) -> Option<DateTime<Utc>> {
        let mut cursor = from.with_timezone(tz).naive_local();
        for _ in 0..10_000 {
            let n = self.next_after_naive(cursor)?;
            match tz.from_local_datetime(&n) {
                LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => {
                    let utc = t.with_timezone(&Utc);
                    if utc > from {
                        return Some(utc);
                    }
                }
                LocalResult::None => {}
            }
            cursor = n;
        }
        None
    }

    fn next_after_naive(&self, from: NaiveDateTime) -> Option<NaiveDateTime> {
        let mut t = from.with_second(0)?.with_nanosecond(0)? + Duration::minutes(1);
        let limit = from + Duration::days(366 * 5);
        while t < limit {
            if !self.months[t.month() as usize] {
                let (y, m) = if t.month() == 12 {
                    (t.year() + 1, 1)
                } else {
                    (t.year(), t.month() + 1)
                };
                t = NaiveDate::from_ymd_opt(y, m, 1)?.and_hms_opt(0, 0, 0)?;
                continue;
            }
            if !self.day_matches(t.date()) {
                t = (t.date() + Duration::days(1)).and_hms_opt(0, 0, 0)?;
                continue;
            }
            if !self.hours[t.hour() as usize] {
                t = t.with_minute(0)? + Duration::hours(1);
                continue;
            }
            if !self.minutes[t.minute() as usize] {
                t += Duration::minutes(1);
                continue;
            }
            return Some(t);
        }
        None
    }
}

fn last_day(y: i32, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    (NaiveDate::from_ymd_opt(ny, nm, 1).unwrap() - Duration::days(1)).day()
}

/// `Utilities::getScheduleNextRunDate` from now.
pub fn next_run(
    minute: &str,
    hour: &str,
    dom: &str,
    month: &str,
    dow: &str,
) -> Option<DateTime<Utc>> {
    Cron::parse(minute, hour, dom, month, dow)?.next_after_in(Utc::now(), &crate::tz::get())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn next(expr: &str, from: &str) -> String {
        let p: Vec<&str> = expr.split(' ').collect();
        Cron::parse(p[0], p[1], p[2], p[3], p[4])
            .unwrap()
            .next_after(at(from))
            .unwrap()
            .to_rfc3339()
    }

    #[test]
    fn next_run_in_app_timezone() {
        let c = Cron::parse("0", "3", "*", "*", "*").unwrap();
        let tz: chrono_tz::Tz = "Europe/Bucharest".parse().unwrap();
        // 03:00 in Bucharest (UTC+2 in winter) is 01:00 UTC.
        assert_eq!(
            c.next_after_in(at("2026-12-28T10:00:00Z"), &tz)
                .unwrap()
                .to_rfc3339(),
            "2026-12-29T01:00:00+00:00"
        );
        // 03:30 on the spring-forward day doesn't exist in Bucharest; the next one is a day later.
        let c = Cron::parse("30", "3", "*", "*", "*").unwrap();
        assert_eq!(
            c.next_after_in(at("2027-03-27T12:00:00Z"), &tz)
                .unwrap()
                .to_rfc3339(),
            "2027-03-29T00:30:00+00:00"
        );
        assert_eq!(
            c.next_after_in(at("2026-12-28T10:00:00Z"), &chrono_tz::UTC)
                .unwrap()
                .to_rfc3339(),
            "2026-12-29T03:30:00+00:00"
        );
    }

    #[test]
    fn next_runs() {
        assert_eq!(
            next("* * * * *", "2026-12-28T10:15:30Z"),
            "2026-12-28T10:16:00+00:00"
        );
        assert_eq!(
            next("*/15 * * * *", "2026-12-28T10:15:00Z"),
            "2026-12-28T10:30:00+00:00"
        );
        assert_eq!(
            next("0 3 * * *", "2026-12-28T10:15:00Z"),
            "2026-12-29T03:00:00+00:00"
        );
        assert_eq!(
            next("0 0 1 1 *", "2026-12-28T10:15:00Z"),
            "2027-01-01T00:00:00+00:00"
        );
        assert_eq!(
            next("30 12 * * MON", "2026-12-28T13:00:00Z"),
            "2027-01-04T12:30:00+00:00"
        );
        assert_eq!(
            next("0 0 * * 7", "2026-12-28T13:00:00Z"),
            "2027-01-03T00:00:00+00:00"
        );
        assert_eq!(
            next("0 0 L * *", "2026-12-28T13:00:00Z"),
            "2026-12-31T00:00:00+00:00"
        );
        assert_eq!(
            next("0 0 29 2 *", "2026-12-28T13:00:00Z"),
            "2028-02-29T00:00:00+00:00"
        );
        // Both day fields restricted: either matches.
        assert_eq!(
            next("0 0 15 * 5", "2027-01-01T13:00:00Z"),
            "2027-01-08T00:00:00+00:00"
        );
        assert_eq!(
            next("0 0 ? * *", "2026-12-28T13:00:00Z"),
            "2026-12-29T00:00:00+00:00"
        );
        assert_eq!(
            next("0 0 15 * ?", "2026-12-28T13:00:00Z"),
            "2027-01-15T00:00:00+00:00"
        );
        assert_eq!(
            next("0 9 * * 1#2", "2026-12-28T10:00:00Z"),
            "2027-01-11T09:00:00+00:00"
        );
        assert_eq!(
            next("0 9 * * 5L", "2026-12-28T10:00:00Z"),
            "2027-01-29T09:00:00+00:00"
        );
    }

    #[test]
    fn invalid() {
        assert!(Cron::parse("60", "*", "*", "*", "*").is_none());
        assert!(Cron::parse("*", "*", "*", "*", "bogus").is_none());
        assert!(Cron::parse("*/0", "*", "*", "*", "*").is_none());
        assert!(Cron::parse("", "*", "*", "*", "*").is_none());
        assert!(Cron::parse("5/20", "*", "*", "*", "*").is_none());
        assert!(Cron::parse("1,,2", "*", "*", "*", "*").is_none());
        assert!(Cron::parse("*", "*", "32", "*", "*").is_none());
        assert!(Cron::parse("5-1", "*", "*", "*", "*").is_some());
    }
}
