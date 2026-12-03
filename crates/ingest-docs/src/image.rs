//! Pictures (photos and screenshots): text by OCR, date from EXIF.

use std::io::Cursor;

use chrono::{DateTime, FixedOffset, NaiveDateTime, Utc};
use vault_core::{DateSource, DocumentKind, TextMethod};

use crate::{DocError, DocOptions, DocStage, Extracted, naive_to_utc, ocr};

pub(crate) fn read(
    bytes: &[u8],
    mime: &str,
    opts: &DocOptions,
    report: &dyn Fn(DocStage),
) -> Result<Extracted, DocError> {
    let mut ex = Extracted::new(DocumentKind::Image, Some(mime));
    let exif = read_exif(bytes, opts.timezone);
    if let Some(info) = &exif
        && let Some(when) = info.taken
        && !crate::plausible_file_date(when)
    {
        ex.notes.push(crate::implausible_date_note(
            "The photo's recorded date taken",
            when,
        ));
    } else if let Some(info) = &exif
        && let Some(when) = info.taken
    {
        ex.strong_date = Some((when, DateSource::Exif));
        if info.taken_without_zone {
            ex.notes.push(
                "The photo's date has no time zone; it was read in the time zone chosen for \
                 this import (or this computer's)."
                    .to_string(),
            );
        }
    }

    if !opts.ocr {
        ex.notes
            .push("Reading text from pictures (OCR) was turned off.".to_string());
        return Ok(ex);
    }
    let Some(engine) = ocr::engine_name() else {
        ex.notes.push(ocr::UNAVAILABLE_NOTE.to_string());
        return Ok(ex);
    };
    if opts.cancelled() {
        return Err(DocError::Cancelled);
    }
    report(DocStage::Ocr { page: 1, pages: 1 });
    match ocr::recognize_image(bytes) {
        Ok(text) if !text.trim().is_empty() => {
            ex.text = Some(text);
            ex.text_method = TextMethod::Ocr {
                engine: engine.to_string(),
            };
        }
        Ok(_) => ex
            .notes
            .push(format!("No text was found in this picture ({engine}).")),
        Err(e) => ex
            .notes
            .push(format!("Text could not be read from this picture: {e}")),
    }
    Ok(ex)
}

struct ExifInfo {
    taken: Option<DateTime<Utc>>,
    taken_without_zone: bool,
}

fn read_exif(bytes: &[u8], tz: Option<chrono_tz::Tz>) -> Option<ExifInfo> {
    let exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(bytes))
        .ok()?;
    let ascii = |tag: exif::Tag| -> Option<String> {
        let field = exif.get_field(tag, exif::In::PRIMARY)?;
        match &field.value {
            exif::Value::Ascii(parts) => parts.first().map(|p| {
                String::from_utf8_lossy(p)
                    .trim()
                    .trim_end_matches('\0')
                    .to_string()
            }),
            _ => None,
        }
    };
    let (stamp, offset) = match ascii(exif::Tag::DateTimeOriginal) {
        Some(stamp) => (Some(stamp), ascii(exif::Tag::OffsetTimeOriginal)),
        None => (
            ascii(exif::Tag::DateTimeDigitized),
            ascii(exif::Tag::OffsetTimeDigitized),
        ),
    };
    let mut taken = None;
    let mut taken_without_zone = false;
    if let Some(stamp) = stamp
        && let Ok(naive) = NaiveDateTime::parse_from_str(&stamp, "%Y:%m:%d %H:%M:%S")
    {
        match offset.as_deref().and_then(parse_offset) {
            Some(offset) => {
                taken = naive
                    .and_local_timezone(offset)
                    .single()
                    .map(|d| d.with_timezone(&Utc));
            }
            None => {
                taken = naive_to_utc(naive, tz);
                taken_without_zone = true;
            }
        }
    }
    Some(ExifInfo {
        taken,
        taken_without_zone,
    })
}

/// `+05:30` / `-05:00`.
fn parse_offset(text: &str) -> Option<FixedOffset> {
    let sign = match text.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let (h, m) = text[1..].split_once(':')?;
    let secs = h.parse::<i32>().ok()? * 3600 + m.parse::<i32>().ok()? * 60;
    FixedOffset::east_opt(sign * secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets() {
        assert_eq!(parse_offset("-05:00"), FixedOffset::west_opt(5 * 3600));
        assert_eq!(
            parse_offset("+05:30"),
            FixedOffset::east_opt(5 * 3600 + 1800)
        );
        assert_eq!(parse_offset("05:00"), None);
    }

    #[test]
    fn not_an_image_has_no_exif() {
        assert!(read_exif(b"nope", None).is_none());
    }
}
