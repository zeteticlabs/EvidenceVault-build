//! Finds calendar dates written in a document's text: ISO (`2025-03-03`), US numeric
//! (`3/3/25`, `03-03-2025`) and written months (`March 3, 2025`, `3 March 2025`).

use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate};
use regex::Regex;
use vault_core::DetectedDate;

use crate::MAX_DETECTED_DATES;

/// Earliest and latest years accepted as real dates (keeps phone numbers and amounts out).
const YEAR_RANGE: std::ops::RangeInclusive<i32> = 1900..=2100;

/// Characters of context kept on each side of a date in its snippet.
const SNIPPET_SIDE: usize = 36;

const MONTHS: &str = r"(jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)";

static ISO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})\b").expect("ISO date pattern is valid")
});
static NUMERIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(\d{1,2})([/-])(\d{1,2})([/-])(\d{4}|\d{2})\b")
        .expect("numeric date pattern is valid")
});
static MONTH_DAY_YEAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b{MONTHS}\.?\s+(\d{{1,2}})(?:st|nd|rd|th)?,?\s+(\d{{4}})\b"
    ))
    .expect("written date pattern is valid")
});
static DAY_MONTH_YEAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(\d{{1,2}})(?:st|nd|rd|th)?\s+(?:of\s+)?{MONTHS}\.?,?\s+(\d{{4}})\b"
    ))
    .expect("written date pattern is valid")
});

/// A numeric date that could mean two different days.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmbiguousDate {
    /// As written, e.g. `03/04/25`.
    pub written: String,
    /// The day it was read as (month first unless day first was asked for).
    pub read_as: NaiveDate,
}

/// What [`detect_dates`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DateScan {
    /// Dates in text order, at most [`MAX_DETECTED_DATES`], duplicates (same date and words)
    /// removed.
    pub dates: Vec<DetectedDate>,
    /// The first date that can only be read one way.
    pub first_clear: Option<NaiveDate>,
    /// Numeric dates that could be read two ways (`03/04/25`), in text order.
    pub ambiguous: Vec<AmbiguousDate>,
    /// Dates found beyond the cap and not listed.
    pub not_listed: usize,
}

impl DateScan {
    /// Plain-language notes about ambiguous or unlisted dates.
    pub fn notes(&self, day_first: bool) -> Vec<String> {
        let mut notes = Vec::new();
        if let Some(example) = self.ambiguous.first() {
            let order = if day_first {
                "day first"
            } else {
                "month first, US style"
            };
            let read_as = example.read_as.format("%B %-d, %Y");
            let written = &example.written;
            notes.push(if self.ambiguous.len() == 1 {
                format!(
                    "1 date could be read two ways: {written} was read as {read_as} ({order}). \
                     Check it against the document."
                )
            } else {
                format!(
                    "{} dates could be read two ways, like {written}, read as {read_as} \
                     ({order}). Check them against the document.",
                    self.ambiguous.len()
                )
            });
        }
        if self.not_listed > 0 {
            notes.push(format!(
                "{} more dates were found in the text but not listed (the list stops at {}).",
                self.not_listed, MAX_DETECTED_DATES
            ));
        }
        notes
    }
}

struct Found {
    start: usize,
    end: usize,
    date: NaiveDate,
    ambiguous: bool,
}

/// Finds dates in `text`. Numeric dates are read month first (US) unless `day_first`; a first
/// number above 12 is always read as the day.
pub fn detect_dates(text: &str, day_first: bool) -> DateScan {
    let mut found: Vec<Found> = Vec::new();

    for caps in ISO.captures_iter(text) {
        let (Some(whole), Some(y), Some(m), Some(d)) =
            (caps.get(0), caps.get(1), caps.get(2), caps.get(3))
        else {
            continue;
        };
        if let Some(date) = make_date(num(y.as_str()), num(m.as_str()), num(d.as_str())) {
            found.push(Found {
                start: whole.start(),
                end: whole.end(),
                date,
                ambiguous: false,
            });
        }
    }

    for caps in NUMERIC.captures_iter(text) {
        let (Some(whole), Some(a), Some(sep1), Some(b), Some(sep2), Some(y)) = (
            caps.get(0),
            caps.get(1),
            caps.get(2),
            caps.get(3),
            caps.get(4),
            caps.get(5),
        ) else {
            continue;
        };
        if sep1.as_str() != sep2.as_str() {
            continue;
        }
        let (a, b) = (num(a.as_str()), num(b.as_str()));
        let year = expand_year(num(y.as_str()), y.as_str().len());
        let (month, day, ambiguous) = if a > 12 {
            (b, a, false)
        } else if b > 12 || a == b {
            (a, b, false)
        } else if day_first {
            (b, a, true)
        } else {
            (a, b, true)
        };
        if let Some(date) = make_date(year, month, day) {
            found.push(Found {
                start: whole.start(),
                end: whole.end(),
                date,
                ambiguous,
            });
        }
    }

    for caps in MONTH_DAY_YEAR.captures_iter(text) {
        let (Some(whole), Some(m), Some(d), Some(y)) =
            (caps.get(0), caps.get(1), caps.get(2), caps.get(3))
        else {
            continue;
        };
        if let Some(month) = month_number(m.as_str())
            && let Some(date) = make_date(num(y.as_str()), month, num(d.as_str()))
        {
            found.push(Found {
                start: whole.start(),
                end: whole.end(),
                date,
                ambiguous: false,
            });
        }
    }

    for caps in DAY_MONTH_YEAR.captures_iter(text) {
        let (Some(whole), Some(d), Some(m), Some(y)) =
            (caps.get(0), caps.get(1), caps.get(2), caps.get(3))
        else {
            continue;
        };
        if let Some(month) = month_number(m.as_str())
            && let Some(date) = make_date(num(y.as_str()), month, num(d.as_str()))
        {
            found.push(Found {
                start: whole.start(),
                end: whole.end(),
                date,
                ambiguous: false,
            });
        }
    }

    // Text order; where two patterns overlap, keep the earlier, longer match.
    found.sort_by(|x, y| x.start.cmp(&y.start).then(y.end.cmp(&x.end)));
    let mut kept: Vec<Found> = Vec::new();
    for f in found {
        if kept.last().is_some_and(|last| f.start < last.end) {
            continue;
        }
        kept.push(f);
    }

    let mut scan = DateScan::default();
    for f in kept {
        if f.ambiguous {
            scan.ambiguous.push(AmbiguousDate {
                written: text[f.start..f.end].to_string(),
                read_as: f.date,
            });
        } else if scan.first_clear.is_none() {
            scan.first_clear = Some(f.date);
        }
        let snippet = snippet(text, f.start, f.end);
        if scan
            .dates
            .iter()
            .any(|d| d.date == f.date && d.snippet == snippet)
        {
            continue;
        }
        if scan.dates.len() >= MAX_DETECTED_DATES {
            scan.not_listed += 1;
            continue;
        }
        scan.dates.push(DetectedDate {
            date: f.date,
            snippet,
        });
    }
    scan
}

fn num(s: &str) -> u32 {
    s.parse().unwrap_or(0)
}

/// Two-digit years: 00–69 are 2000–2069, 70–99 are 1970–1999.
fn expand_year(y: u32, digits: usize) -> u32 {
    if digits <= 2 {
        if y < 70 { 2000 + y } else { 1900 + y }
    } else {
        y
    }
}

fn make_date(year: u32, month: u32, day: u32) -> Option<NaiveDate> {
    let year = i32::try_from(year).ok()?;
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    YEAR_RANGE.contains(&date.year()).then_some(date)
}

fn month_number(word: &str) -> Option<u32> {
    let w = word.to_ascii_lowercase();
    let n = match w.get(..3)? {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    Some(n)
}

/// Up to ~80 characters around `start..end`, whitespace collapsed.
fn snippet(text: &str, start: usize, end: usize) -> String {
    let before: String = {
        let head = &text[..start];
        let chars: Vec<char> = head.chars().rev().take(SNIPPET_SIDE).collect();
        chars.into_iter().rev().collect()
    };
    let after: String = text[end..].chars().take(SNIPPET_SIDE).collect();
    let raw = format!("{before}{}{after}", &text[start..end]);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn finds_iso_us_and_written_dates_in_order() {
        let scan = detect_dates(
            "Filed 2025-03-03. Pickup on 3/14/25 and again March 21, 2025; hearing 2 April 2025.",
            false,
        );
        let dates: Vec<_> = scan.dates.iter().map(|x| x.date).collect();
        assert_eq!(
            dates,
            vec![d(2025, 3, 3), d(2025, 3, 14), d(2025, 3, 21), d(2025, 4, 2)]
        );
        assert_eq!(scan.first_clear, Some(d(2025, 3, 3)));
        assert!(scan.ambiguous.is_empty());
        assert!(scan.dates[1].snippet.contains("Pickup on 3/14/25"));
    }

    #[test]
    fn ambiguous_numeric_date_is_read_us_style_and_noted() {
        let scan = detect_dates("Message sent 03/04/25 about the weekend.", false);
        assert_eq!(scan.dates[0].date, d(2025, 3, 4));
        assert_eq!(
            scan.ambiguous,
            vec![AmbiguousDate {
                written: "03/04/25".to_string(),
                read_as: d(2025, 3, 4)
            }]
        );
        assert_eq!(
            scan.first_clear, None,
            "an ambiguous date is not a clear date"
        );
        let notes = scan.notes(false);
        assert_eq!(notes.len(), 1);
        assert_eq!(
            notes[0],
            "1 date could be read two ways: 03/04/25 was read as March 4, 2025 (month first, \
             US style). Check it against the document."
        );
    }

    #[test]
    fn ambiguous_numeric_date_day_first_when_asked() {
        let scan = detect_dates("Message sent 03/04/25.", true);
        assert_eq!(scan.dates[0].date, d(2025, 4, 3));
        assert!(scan.notes(true)[0].contains("read as April 3, 2025 (day first)"));
    }

    #[test]
    fn day_above_twelve_settles_the_order() {
        let filler = "x ".repeat(40);
        let scan = detect_dates(&format!("on 13/04/2025 {filler} and 04/13/2025"), false);
        let dates: Vec<_> = scan.dates.iter().map(|x| x.date).collect();
        assert_eq!(dates, vec![d(2025, 4, 13), d(2025, 4, 13)]);
        assert!(scan.ambiguous.is_empty());
        assert_eq!(scan.first_clear, Some(d(2025, 4, 13)));
    }

    #[test]
    fn same_day_and_month_is_not_ambiguous() {
        let scan = detect_dates("3/3/25", false);
        assert_eq!(scan.dates[0].date, d(2025, 3, 3));
        assert!(scan.ambiguous.is_empty());
    }

    #[test]
    fn written_month_forms() {
        for text in [
            "March 3, 2025",
            "Mar 3 2025",
            "Mar. 3rd, 2025",
            "3 March 2025",
            "3rd of March, 2025",
            "MARCH 3, 2025",
        ] {
            let scan = detect_dates(text, false);
            assert_eq!(scan.dates.len(), 1, "{text}");
            assert_eq!(scan.dates[0].date, d(2025, 3, 3), "{text}");
        }
    }

    #[test]
    fn invalid_and_implausible_dates_are_skipped() {
        let scan = detect_dates(
            "2/30/2025, 13/13/25, 2025-13-01, call +1 555 0123, 1/2/3456, total 12-31",
            false,
        );
        assert!(scan.dates.is_empty(), "{:?}", scan.dates);
    }

    #[test]
    fn mixed_separators_are_not_a_date() {
        assert!(detect_dates("3/4-25", false).dates.is_empty());
    }

    #[test]
    fn cap_at_fifty_with_a_note() {
        let text: String = (1..=28)
            .flat_map(|day| [format!("2025-01-{day:02} "), format!("2025-02-{day:02} ")])
            .collect();
        let scan = detect_dates(&text, false);
        assert_eq!(scan.dates.len(), MAX_DETECTED_DATES);
        assert_eq!(scan.not_listed, 6);
        assert!(scan.notes(false).iter().any(|n| n.contains("6 more dates")));
    }

    #[test]
    fn duplicates_are_listed_once() {
        let scan = detect_dates("x 2025-03-03 x\n\nx 2025-03-03 x", false);
        assert_eq!(scan.dates.len(), 1);
    }

    #[test]
    fn snippet_is_short_and_handles_multibyte_text() {
        let text = format!(
            "{} — rendez-vous le 2025-03-03 à l’école {}",
            "é".repeat(60),
            "ü".repeat(60)
        );
        let scan = detect_dates(&text, false);
        assert_eq!(scan.dates.len(), 1);
        let n = scan.dates[0].snippet.chars().count();
        assert!(n <= 2 * SNIPPET_SIDE + 10, "{n}");
        assert!(scan.dates[0].snippet.contains("2025-03-03"));
    }
}
