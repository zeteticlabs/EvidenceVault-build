//! Time zones and the dates people type on the command line.

use std::str::FromStr;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;

/// The zone named by `--tz`, else this computer's zone, else UTC (with a warning).
pub fn zone(requested: Option<&str>) -> Result<Tz> {
    if let Some(name) = requested {
        return Tz::from_str(name.trim()).map_err(|_| {
            anyhow!("unknown time zone {name:?}; use an IANA name such as America/Los_Angeles")
        });
    }
    match iana_time_zone::get_timezone()
        .ok()
        .and_then(|name| Tz::from_str(&name).ok())
    {
        Some(tz) => Ok(tz),
        None => {
            eprintln!(
                "Warning: could not tell this computer's time zone; using UTC. Pass --tz to choose."
            );
            Ok(Tz::UTC)
        }
    }
}

/// A half-open range of instants: `since` inclusive, `until` exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Range {
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
}

impl Range {
    /// Parses `--since` / `--until`. A bare date for `--until` includes that whole day.
    pub fn parse(since: Option<&str>, until: Option<&str>, tz: Tz) -> Result<Range> {
        let since = since
            .map(|s| parse_instant(s, tz, false).with_context(|| format!("--since {s:?}")))
            .transpose()?;
        let until = until
            .map(|s| parse_instant(s, tz, true).with_context(|| format!("--until {s:?}")))
            .transpose()?;
        if let (Some(s), Some(u)) = (since, until)
            && s >= u
        {
            bail!("--since must be earlier than --until");
        }
        Ok(Range { since, until })
    }

    /// The range in words, with both the local and the UTC instants.
    pub fn describe(&self, tz: Tz) -> String {
        let show = |t: DateTime<Utc>| format!("{} ({})", local(t, tz), t.to_rfc3339());
        match (self.since, self.until) {
            (None, None) => "all dates".to_string(),
            (Some(s), None) => format!("sent at or after {}", show(s)),
            (None, Some(u)) => format!("sent before {}", show(u)),
            (Some(s), Some(u)) => {
                format!("sent at or after {} and before {}", show(s), show(u))
            }
        }
    }
}

/// Accepts RFC 3339 (`2024-03-01T09:00:00-08:00`), a local date and time
/// (`2024-03-01 09:00`, `2024-03-01T09:00:00`) or a local date (`2024-03-01`).
/// With `end_of_day`, a bare date means the start of the next day.
pub fn parse_instant(text: &str, tz: Tz, end_of_day: bool) -> Result<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(text) {
        return Ok(t.with_timezone(&Utc));
    }
    for format in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(text, format) {
            return in_zone(naive, tz);
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        let day = if end_of_day {
            date.succ_opt()
                .ok_or_else(|| anyhow!("date is out of range"))?
        } else {
            date
        };
        return start_of_day(day, tz);
    }
    bail!("not a date; use YYYY-MM-DD, YYYY-MM-DD HH:MM, or an RFC 3339 time")
}

/// The first instant of a local day. Where the clocks skip midnight (spring forward at
/// 00:00, as in America/Santiago), the day starts at the first local minute that exists.
fn start_of_day(day: NaiveDate, tz: Tz) -> Result<DateTime<Utc>> {
    let midnight = day
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| anyhow!("date is out of range"))?;
    // Clock changes skip at most a few hours.
    for minute in 0..=(6 * 60) {
        let local = midnight + chrono::Duration::minutes(minute);
        if let Some(t) = tz.from_local_datetime(&local).earliest() {
            return Ok(t.with_timezone(&Utc));
        }
    }
    in_zone(midnight, tz)
}

fn in_zone(naive: NaiveDateTime, tz: Tz) -> Result<DateTime<Utc>> {
    tz.from_local_datetime(&naive)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
        .ok_or_else(|| anyhow!("{naive} does not exist in {tz} (the clocks skipped it)"))
}

/// `2024-03-01 07:00 PST`.
pub fn local(t: DateTime<Utc>, tz: Tz) -> String {
    t.with_timezone(&tz).format("%Y-%m-%d %H:%M %Z").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_dates_are_local_days_and_until_includes_the_day() {
        let tz: Tz = "America/Los_Angeles".parse().unwrap();
        let r = Range::parse(Some("2024-03-01"), Some("2024-03-01"), tz).unwrap();
        assert_eq!(r.since.unwrap().to_rfc3339(), "2024-03-01T08:00:00+00:00");
        assert_eq!(r.until.unwrap().to_rfc3339(), "2024-03-02T08:00:00+00:00");
    }

    #[test]
    fn exact_times_and_offsets() {
        let tz = Tz::UTC;
        let t = parse_instant("2024-03-01T09:30:00-08:00", tz, true).unwrap();
        assert_eq!(t.to_rfc3339(), "2024-03-01T17:30:00+00:00");
        let t = parse_instant("2024-03-01 09:30", tz, true).unwrap();
        assert_eq!(t.to_rfc3339(), "2024-03-01T09:30:00+00:00");
        assert!(parse_instant("March 1st", tz, false).is_err());
        assert!(Range::parse(Some("2024-03-02"), Some("2024-03-01"), tz).is_err());
    }

    #[test]
    fn bare_dates_work_where_midnight_is_skipped() {
        // Chile springs forward at 00:00 on 2024-09-08: the day starts at 01:00 (-03).
        let tz: Tz = "America/Santiago".parse().unwrap();
        let since = parse_instant("2024-09-08", tz, false).unwrap();
        assert_eq!(since.to_rfc3339(), "2024-09-08T04:00:00+00:00");
        let until = parse_instant("2024-09-07", tz, true).unwrap();
        assert_eq!(until, since);
        let r = Range::parse(Some("2024-09-07"), Some("2024-09-08"), tz).unwrap();
        assert_eq!(r.since.unwrap().to_rfc3339(), "2024-09-07T04:00:00+00:00");
        assert_eq!(r.until.unwrap().to_rfc3339(), "2024-09-09T03:00:00+00:00");
        // An explicit time inside the gap is still refused.
        assert!(parse_instant("2024-09-08 00:30", tz, false).is_err());
    }

    #[test]
    fn skipped_local_time_is_refused() {
        let tz: Tz = "America/Los_Angeles".parse().unwrap();
        assert!(parse_instant("2024-03-10 02:30", tz, false).is_err());
    }

    #[test]
    fn unknown_zone_is_refused() {
        assert!(zone(Some("Mars/Olympus")).is_err());
        assert_eq!(zone(Some("UTC")).unwrap(), Tz::UTC);
    }
}
