//! Timestamps are stored as fixed-width RFC 3339 UTC text with nanoseconds
//! (`2024-03-01T18:04:05.123000000Z`), so text order equals time order.

use chrono::{DateTime, SecondsFormat, Utc};

use crate::error::{Result, VaultError};

pub(crate) fn fmt_ts(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

pub(crate) fn parse_ts(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| VaultError::Corrupt(format!("bad timestamp {s:?}: {e}")))
}

pub(crate) fn parse_opt_ts(s: Option<String>) -> Result<Option<DateTime<Utc>>> {
    s.as_deref().map(parse_ts).transpose()
}
