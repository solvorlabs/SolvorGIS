//! The UTC time model (decision 0019).
//!
//! Every time Solvor stores is an RFC 3339 instant normalised to `YYYY-MM-DDTHH:MM:SSZ` (UTC,
//! whole seconds), so stored times compare correctly as text in SQLite, PostgreSQL and the
//! expression language. A temporal filter is always the half-open interval `[start, end)`:
//! a row at exactly `end` belongs to the next frame, never to two frames.

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

pub const FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";

/// Parse an instant: RFC 3339 with any offset, `YYYY-MM-DD HH:MM[:SS]` (taken as UTC),
/// `YYYY-MM-DD` (midnight UTC) or `YYYYMMDD`.
pub fn parse(s: &str) -> Result<DateTime<Utc>> {
    let t = s.trim();
    if let Ok(d) = DateTime::parse_from_rfc3339(t) {
        return Ok(d.with_timezone(&Utc));
    }
    let naive = t.trim_end_matches('Z');
    for f in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
        "%Y:%m:%d %H:%M:%S",
    ] {
        if let Ok(d) = NaiveDateTime::parse_from_str(naive, f) {
            return Ok(Utc.from_utc_datetime(&d));
        }
    }
    for f in ["%Y-%m-%d", "%Y%m%d"] {
        if let Ok(d) = NaiveDate::parse_from_str(naive, f) {
            return Ok(Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0).expect("midnight")));
        }
    }
    bail!("'{s}' is not a date or time (expected RFC 3339, e.g. 2025-06-13T10:20:31Z)")
}

/// Normalise to the stored form.
pub fn normalize(s: &str) -> Result<String> {
    Ok(format(parse(s)?))
}

pub fn format(t: DateTime<Utc>) -> String {
    t.format(FORMAT).to_string()
}

/// A half-open UTC interval `[start, end)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interval {
    pub start: String,
    pub end: String,
}

impl Interval {
    pub fn new(start: &str, end: &str) -> Result<Self> {
        let (a, b) = (parse(start)?, parse(end)?);
        if b <= a {
            bail!("the end of a time interval must be after its start ({start} → {end})");
        }
        Ok(Self { start: format(a), end: format(b) })
    }
    /// Does an instant fall inside `[start, end)`?
    pub fn contains(&self, t: &str) -> bool {
        normalize(t).is_ok_and(|t| t >= self.start && t < self.end)
    }
    /// Does the content interval `[a, b)` overlap this interval? (`b = None`: an instant.)
    pub fn overlaps(&self, a: &str, b: Option<&str>) -> bool {
        let Ok(a) = normalize(a) else { return false };
        match b.and_then(|b| normalize(b).ok()) {
            Some(b) if b > a => a < self.end && b > self.start,
            _ => a >= self.start && a < self.end,
        }
    }
    /// The filter expression for rows whose time field falls in the interval.
    pub fn filter(&self, field: &str) -> String {
        let f = field.replace('"', "\"\"");
        format!("\"{f}\" >= '{}' AND \"{f}\" < '{}'", self.start, self.end)
    }
}

/// Frame step of the time slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    Hour,
    Day,
    Week,
    Month,
    Year,
}

fn add(t: DateTime<Utc>, step: Step) -> DateTime<Utc> {
    match step {
        Step::Hour => t + Duration::hours(1),
        Step::Day => t + Duration::days(1),
        Step::Week => t + Duration::weeks(1),
        Step::Month => {
            let (y, m) = if t.month() == 12 { (t.year() + 1, 1) } else { (t.year(), t.month() + 1) };
            Utc.with_ymd_and_hms(y, m, 1, 0, 0, 0).single().unwrap_or(t + Duration::days(31))
        }
        Step::Year => {
            Utc.with_ymd_and_hms(t.year() + 1, 1, 1, 0, 0, 0).single().unwrap_or(t + Duration::days(366))
        }
    }
}

fn floor(t: DateTime<Utc>, step: Step) -> DateTime<Utc> {
    let d = t.date_naive();
    let midnight = |d: NaiveDate| Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0).expect("midnight"));
    match step {
        Step::Hour => {
            Utc.with_ymd_and_hms(t.year(), t.month(), t.day(), t.hour(), 0, 0).single().unwrap_or(t)
        }
        Step::Day => midnight(d),
        Step::Week => midnight(d - Duration::days(d.weekday().num_days_from_monday() as i64)),
        Step::Month => midnight(NaiveDate::from_ymd_opt(t.year(), t.month(), 1).expect("first")),
        Step::Year => midnight(NaiveDate::from_ymd_opt(t.year(), 1, 1).expect("first")),
    }
}

/// Consecutive frames covering `[start, end)` at `step`, aligned to calendar boundaries (UTC).
pub fn frames(start: &str, end: &str, step: Step, max: usize) -> Result<Vec<Interval>> {
    let (a, b) = (parse(start)?, parse(end)?);
    if b <= a {
        bail!("the time range is empty");
    }
    let mut out = Vec::new();
    let mut t = floor(a, step);
    while t < b {
        let n = add(t, step);
        out.push(Interval { start: format(t), end: format(n) });
        if out.len() > max {
            return Err(anyhow!("more than {max} frames; choose a longer step"));
        }
        t = n;
    }
    Ok(out)
}

/// A date in a file name (`2025-06-13`, `20250613` or `2025_06_13`), as a one-day interval.
pub fn date_from_name(name: &str) -> Option<Interval> {
    let b = name.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    for i in 0..b.len() {
        if i > 0 && digit(i - 1) {
            continue;
        }
        let candidates = [
            (
                10,
                (i + 4 < b.len() && matches!(b[i + 4], b'-' | b'_'))
                    && (i + 7 < b.len() && b[i + 7] == b[i + 4]),
            ),
            (8, true),
        ];
        for (len, sep_ok) in candidates {
            if !sep_ok || i + len > b.len() || digit(i + len) {
                continue;
            }
            let s = &name[i..i + len];
            let compact: String = s.chars().filter(char::is_ascii_digit).collect();
            if compact.len() != 8 || (len == 10 && s.chars().filter(char::is_ascii_digit).count() != 8) {
                continue;
            }
            if let Ok(d) = NaiveDate::parse_from_str(&compact, "%Y%m%d")
                && (1950..=2100).contains(&d.year())
            {
                let a = Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0)?);
                return Some(Interval { start: format(a), end: format(a + Duration::days(1)) });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_offsets_and_dates() {
        assert_eq!(normalize("2025-06-13T12:20:31+02:00").unwrap(), "2025-06-13T10:20:31Z");
        assert_eq!(normalize("2025-06-13T10:20:31.024Z").unwrap(), "2025-06-13T10:20:31Z");
        assert_eq!(normalize("2025-06-13").unwrap(), "2025-06-13T00:00:00Z");
        assert_eq!(normalize("20250613").unwrap(), "2025-06-13T00:00:00Z");
        assert!(normalize("June").is_err());
    }

    #[test]
    fn half_open_bounds() {
        let i = Interval::new("2025-06-01", "2025-06-02").unwrap();
        assert!(i.contains("2025-06-01T00:00:00Z"));
        assert!(i.contains("2025-06-01T23:59:59Z"));
        assert!(!i.contains("2025-06-02T00:00:00Z"));
        assert!(!i.contains("2025-05-31T23:59:59Z"));
        // An interval ending exactly at the frame start does not overlap it.
        assert!(!i.overlaps("2025-05-31T00:00:00Z", Some("2025-06-01T00:00:00Z")));
        assert!(i.overlaps("2025-05-31T12:00:00Z", Some("2025-06-01T00:00:01Z")));
        assert_eq!(
            i.filter("time"),
            "\"time\" >= '2025-06-01T00:00:00Z' AND \"time\" < '2025-06-02T00:00:00Z'"
        );
        assert!(Interval::new("2025-06-02", "2025-06-01").is_err());
    }

    #[test]
    fn calendar_frames() {
        let f = frames("2025-06-13T10:00:00Z", "2025-06-16T00:00:00Z", Step::Day, 100).unwrap();
        assert_eq!(f.len(), 3);
        assert_eq!(f[0].start, "2025-06-13T00:00:00Z");
        assert_eq!(f[2].end, "2025-06-16T00:00:00Z");
        let m = frames("2025-01-15", "2025-04-01", Step::Month, 100).unwrap();
        assert_eq!(m.iter().map(|i| &i.start[..7]).collect::<Vec<_>>(), ["2025-01", "2025-02", "2025-03"]);
        let w = frames("2025-06-13", "2025-06-20", Step::Week, 100).unwrap();
        assert_eq!(w[0].start, "2025-06-09T00:00:00Z"); // Monday
        assert!(frames("2025-01-01", "2026-01-01", Step::Hour, 100).is_err());
    }

    #[test]
    fn dates_in_file_names() {
        assert_eq!(date_from_name("s2_firenze_2025-06-13.tif").unwrap().start, "2025-06-13T00:00:00Z");
        assert_eq!(date_from_name("LC09_L2SP_192029_20250704_02_T1").unwrap().start, "2025-07-04T00:00:00Z");
        assert!(date_from_name("worldpop_delft.tif").is_none());
        assert!(date_from_name("id_123456789012").is_none());
    }
}
