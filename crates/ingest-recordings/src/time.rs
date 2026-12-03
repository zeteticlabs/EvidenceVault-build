//! Recorded time: every source is read, the first in the order of section 2.2 wins, and a
//! source that disagrees by more than [`TIME_DISAGREE_SECS`] makes the time need a check.

use std::path::Path;
use std::sync::LazyLock;
use std::time::SystemTime;

use chrono::{DateTime, Duration, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use regex::Regex;

use crate::header::{mp4_creation_time, tag_time};
use crate::{RecordedTime, TIME_DISAGREE_SECS, TimeSource};

/// Seconds from 1970-01-01 to 2001-01-01 (Core Data's reference date).
const CORE_DATA_EPOCH: i64 = 978_307_200;

/// Core Data time (seconds since 2001-01-01 00:00:00 UTC, fractions kept to the millisecond).
pub fn core_data_time(secs: f64) -> Option<DateTime<Utc>> {
    if !secs.is_finite() || secs.abs() > 1e11 {
        return None;
    }
    let ms = (secs * 1000.0).round() as i64;
    DateTime::from_timestamp_millis(CORE_DATA_EPOCH * 1000 + ms)
}

/// A wall-clock time in `tz` to UTC. An ambiguous time (the hour repeated when clocks go
/// back) is the earlier one; a time inside the hour skipped when clocks go forward is read
/// one hour later (the clock jumped past it), which is the same instant read with the offset
/// before the jump.
pub(crate) fn local_to_utc(n: NaiveDateTime, tz: Tz) -> Option<DateTime<Utc>> {
    match tz.from_local_datetime(&n) {
        LocalResult::Single(t) => Some(t.with_timezone(&Utc)),
        LocalResult::Ambiguous(a, _) => Some(a.with_timezone(&Utc)),
        LocalResult::None => tz
            .from_local_datetime(&(n + Duration::hours(1)))
            .earliest()
            .map(|t| t.with_timezone(&Utc)),
    }
}

/// File-name patterns: (regex, has separators). Each captures Y, M, D, h, m, s.
static NAME_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // Voice Memos: "20250314 180200" optionally followed by "-<hex>".
        r"(?:^|[^0-9])(\d{4})(\d{2})(\d{2}) (\d{2})(\d{2})(\d{2})(?:-[0-9A-Fa-f]+)?(?:$|[^0-9])",
        r"(?:^|[^0-9])(\d{4})-(\d{2})-(\d{2}) (\d{2})\.(\d{2})\.(\d{2})(?:$|[^0-9])",
        r"(?:^|[^0-9])(\d{4})-(\d{2})-(\d{2})_(\d{2})-(\d{2})-(\d{2})(?:$|[^0-9])",
        // "20250314_180200", with any prefix such as "Recording_".
        r"(?:^|[^0-9])(\d{4})(\d{2})(\d{2})_(\d{2})(\d{2})(\d{2})(?:$|[^0-9])",
    ]
    .iter()
    .filter_map(|p| Regex::new(p).ok())
    .collect()
});

/// A time in the file name (`YYYYMMDD HHMMSS[-hex]`, `YYYY-MM-DD HH.MM.SS`,
/// `YYYY-MM-DD_HH-MM-SS`, `[prefix]YYYYMMDD_HHMMSS`), read as local time in `tz`.
pub fn time_from_file_name(name: &str, tz: Tz) -> Option<DateTime<Utc>> {
    let stem = Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string());
    for re in NAME_PATTERNS.iter() {
        let Some(c) = re.captures(&stem) else {
            continue;
        };
        let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
        let year = i32::try_from(n(1)?).ok()?;
        if !(2001..=2100).contains(&year) {
            continue;
        }
        let Some(date) = NaiveDate::from_ymd_opt(year, n(2)?, n(3)?) else {
            continue;
        };
        let Some(naive) = date.and_hms_opt(n(4)?, n(5)?, n(6)?) else {
            continue;
        };
        return local_to_utc(naive, tz);
    }
    None
}

/// The local wall-clock form used in notes: "2025-03-12 09:40".
fn local(t: DateTime<Utc>, tz: Tz) -> String {
    t.with_timezone(&tz).format("%Y-%m-%d %H:%M").to_string()
}

/// How a losing source is named in a note.
fn says(source: TimeSource) -> &'static str {
    match source {
        TimeSource::VoiceMemosDb => "Voice Memos says",
        TimeSource::Mp4Header => "The recording file says",
        TimeSource::Tag => "The file's details say",
        TimeSource::FileName => "The file name says",
        TimeSource::FileModified => "The file's date on this computer says",
        TimeSource::Unknown => "Another source says",
    }
}

/// Picks the first of `found` (already in order of preference); every other source further
/// apart than [`TIME_DISAGREE_SECS`] is named in the note and makes the time need a check.
/// Nothing found: the file's modified time (needs a check), else unknown.
pub(crate) fn choose(
    found: &[(TimeSource, DateTime<Utc>)],
    modified: Option<DateTime<Utc>>,
    tz: Tz,
) -> RecordedTime {
    let Some(&(source, utc)) = found.first() else {
        return match modified {
            Some(m) => RecordedTime {
                utc: Some(m),
                source: TimeSource::FileModified,
                note: Some("Time from the file's date on this computer: check it".into()),
                needs_check: true,
            },
            None => RecordedTime {
                utc: None,
                source: TimeSource::Unknown,
                note: None,
                needs_check: true,
            },
        };
    };
    let losing: Vec<String> = found[1..]
        .iter()
        .filter(|(_, t)| (*t - utc).num_seconds().abs() > TIME_DISAGREE_SECS)
        .map(|(s, t)| format!("{} {} (case time)", says(*s), local(*t, tz)))
        .collect();
    let needs_check = !losing.is_empty();
    let note = if needs_check {
        Some(losing.join("; "))
    } else if source == TimeSource::FileName {
        Some(TimeSource::FileName.words().to_string())
    } else {
        None
    };
    RecordedTime {
        utc: Some(utc),
        source,
        note,
        needs_check,
    }
}

/// The recorded time of a file on this computer, in this order: MP4 header, tag, file name,
/// the file's modified time, unknown. `bytes` are the file's bytes (or those
/// [`crate::probe_bytes`] read from a large file).
pub fn recorded_time(
    path: &Path,
    bytes: &[u8],
    modified: Option<SystemTime>,
    tz: Tz,
) -> RecordedTime {
    let ext = path.extension().and_then(|e| e.to_str());
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut found = Vec::new();
    if let Some(t) = mp4_creation_time(bytes) {
        found.push((TimeSource::Mp4Header, t));
    }
    if let Some(t) = tag_time(bytes, ext, tz) {
        found.push((TimeSource::Tag, t));
    }
    if let Some(t) = time_from_file_name(&name, tz) {
        found.push((TimeSource::FileName, t));
    }
    choose(&found, modified.map(DateTime::<Utc>::from), tz)
}
